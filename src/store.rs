//! SQLite storage for clipboard history.
//!
//! Every copy is written to the database: the content itself is stored once in
//! `clips` (deduplicated by hash) and each individual copy is logged as a row in
//! `copy_events`. Nothing is deleted automatically; the time range in Settings
//! only controls what the popup shows.

use std::path::Path;

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};

use crate::range::Range;

/// What was on the clipboard.
#[derive(Debug, Clone, PartialEq)]
pub enum Payload {
    Text { text: String, html: Option<String> },
    Image { png: Vec<u8>, width: u32, height: u32 },
    Files(Vec<String>),
}

impl Payload {
    pub fn kind(&self) -> &'static str {
        match self {
            Payload::Text { .. } => "text",
            Payload::Image { .. } => "image",
            Payload::Files(_) => "files",
        }
    }

    fn hash(&self) -> String {
        let mut h = Sha256::new();
        h.update(self.kind().as_bytes());
        h.update([0]);
        match self {
            Payload::Text { text, .. } => h.update(text.as_bytes()),
            Payload::Image { png, .. } => h.update(png),
            Payload::Files(files) => {
                for f in files {
                    h.update(f.as_bytes());
                    h.update([0]);
                }
            }
        }
        h.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }
}

/// A row for the popup list (no full image blob).
#[derive(Debug, Clone)]
pub struct ClipSummary {
    pub id: i64,
    pub kind: String,
    pub text: String,
    pub thumb_png: Option<Vec<u8>>,
    pub width: u32,
    pub height: u32,
    pub last_copied_at: i64,
    pub copy_count: i64,
    pub pinned: bool,
}

pub struct Store {
    conn: Connection,
}

const SCHEMA: &str = r#"
PRAGMA foreign_keys = ON;
CREATE TABLE IF NOT EXISTS clips (
    id              INTEGER PRIMARY KEY,
    hash            TEXT    NOT NULL UNIQUE,
    kind            TEXT    NOT NULL,          -- text | image | files
    text            TEXT,                      -- text, or file paths joined by '\n'
    html            TEXT,
    image_png       BLOB,
    thumb_png       BLOB,
    width           INTEGER NOT NULL DEFAULT 0,
    height          INTEGER NOT NULL DEFAULT 0,
    first_copied_at INTEGER NOT NULL,          -- unix ms
    last_copied_at  INTEGER NOT NULL,          -- unix ms
    copy_count      INTEGER NOT NULL DEFAULT 1,
    pinned          INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS clips_last ON clips(last_copied_at DESC);
CREATE TABLE IF NOT EXISTS copy_events (
    id         INTEGER PRIMARY KEY,
    clip_id    INTEGER NOT NULL REFERENCES clips(id) ON DELETE CASCADE,
    copied_at  INTEGER NOT NULL,               -- unix ms
    source_app TEXT
);
CREATE INDEX IF NOT EXISTS copy_events_clip ON copy_events(clip_id, copied_at);
CREATE INDEX IF NOT EXISTS copy_events_time ON copy_events(copied_at);
CREATE TABLE IF NOT EXISTS settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
"#;

const SUMMARY_COLS: &str =
    "c.id, c.kind, COALESCE(c.text, ''), c.thumb_png, c.width, c.height, c.last_copied_at, c.copy_count, c.pinned";

/// How many unpinned items the "like Windows" mode shows (Windows keeps 25).
pub const WINDOWS_LIKE_LIMIT: i64 = 25;
const MAX_ROWS: i64 = 500;

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        Self::init(conn)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(SCHEMA)?;
        Ok(Self { conn })
    }

    /// Save one copy. Returns the clip id.
    pub fn record(
        &mut self,
        payload: &Payload,
        thumb_png: Option<&[u8]>,
        source_app: Option<&str>,
        now_ms: i64,
    ) -> Result<i64> {
        let hash = payload.hash();
        let tx = self.conn.transaction()?;
        let existing: Option<i64> = tx
            .query_row("SELECT id FROM clips WHERE hash = ?1", [&hash], |r| r.get(0))
            .optional()?;
        let id = match existing {
            Some(id) => {
                tx.execute(
                    "UPDATE clips SET last_copied_at = ?2, copy_count = copy_count + 1 WHERE id = ?1",
                    params![id, now_ms],
                )?;
                id
            }
            None => {
                let (text, html, png, w, h) = match payload {
                    Payload::Text { text, html } => (Some(text.clone()), html.clone(), None, 0, 0),
                    Payload::Image { png, width, height } => {
                        (None, None, Some(png.as_slice()), *width, *height)
                    }
                    Payload::Files(files) => (Some(files.join("\n")), None, None, 0, 0),
                };
                tx.execute(
                    "INSERT INTO clips (hash, kind, text, html, image_png, thumb_png, width, height,
                                        first_copied_at, last_copied_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
                    params![hash, payload.kind(), text, html, png, thumb_png, w, h, now_ms],
                )?;
                tx.last_insert_rowid()
            }
        };
        tx.execute(
            "INSERT INTO copy_events (clip_id, copied_at, source_app) VALUES (?1, ?2, ?3)",
            params![id, now_ms, source_app],
        )?;
        tx.commit()?;
        Ok(id)
    }

    /// Items for the popup: pinned first, then newest first.
    /// A non-empty `search` looks through the whole history, ignoring the range.
    pub fn list(&self, range: &Range, search: &str, now_ms: i64) -> Result<Vec<ClipSummary>> {
        let search = search.trim();
        let order = "ORDER BY c.pinned DESC, c.last_copied_at DESC";
        if !search.is_empty() {
            let like = format!("%{}%", search.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
            let sql = format!(
                "SELECT {SUMMARY_COLS} FROM clips c WHERE c.text LIKE ?1 ESCAPE '\\' {order} LIMIT {MAX_ROWS}"
            );
            return self.query(&sql, params![like]);
        }
        match range {
            Range::WindowsLike => {
                let sql = format!(
                    "SELECT * FROM (SELECT {SUMMARY_COLS} FROM clips c WHERE c.pinned = 1)
                     UNION ALL
                     SELECT * FROM (SELECT {SUMMARY_COLS} FROM clips c WHERE c.pinned = 0
                                    ORDER BY c.last_copied_at DESC LIMIT {WINDOWS_LIKE_LIMIT})
                     ORDER BY 9 DESC, 7 DESC"
                );
                self.query(&sql, [])
            }
            _ => {
                let (from, to) = range.bounds(now_ms).expect("time range");
                let sql = format!(
                    "SELECT {SUMMARY_COLS} FROM clips c
                     WHERE c.pinned = 1 OR EXISTS (
                        SELECT 1 FROM copy_events e
                        WHERE e.clip_id = c.id AND e.copied_at BETWEEN ?1 AND ?2)
                     {order} LIMIT {MAX_ROWS}"
                );
                self.query(&sql, params![from, to])
            }
        }
    }

    fn query<P: rusqlite::Params>(&self, sql: &str, p: P) -> Result<Vec<ClipSummary>> {
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(p, |r| {
            Ok(ClipSummary {
                id: r.get(0)?,
                kind: r.get(1)?,
                text: r.get(2)?,
                thumb_png: r.get(3)?,
                width: r.get(4)?,
                height: r.get(5)?,
                last_copied_at: r.get(6)?,
                copy_count: r.get(7)?,
                pinned: r.get::<_, i64>(8)? != 0,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Full content of a clip, for pasting.
    pub fn payload(&self, id: i64) -> Result<Option<Payload>> {
        self.conn
            .query_row(
                "SELECT kind, text, html, image_png, width, height FROM clips WHERE id = ?1",
                [id],
                |r| {
                    let kind: String = r.get(0)?;
                    let text: Option<String> = r.get(1)?;
                    Ok(match kind.as_str() {
                        "image" => Payload::Image {
                            png: r.get::<_, Option<Vec<u8>>>(3)?.unwrap_or_default(),
                            width: r.get(4)?,
                            height: r.get(5)?,
                        },
                        "files" => Payload::Files(
                            text.unwrap_or_default().lines().map(str::to_owned).collect(),
                        ),
                        _ => Payload::Text { text: text.unwrap_or_default(), html: r.get(2)? },
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn set_pinned(&self, id: i64, pinned: bool) -> Result<()> {
        self.conn
            .execute("UPDATE clips SET pinned = ?2 WHERE id = ?1", params![id, pinned as i64])?;
        Ok(())
    }

    /// Delete one item the user removed by hand (e.g. a copied password).
    pub fn delete(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM clips WHERE id = ?1", [id])?;
        Ok(())
    }

    /// (number of distinct items, number of copy events)
    pub fn counts(&self) -> Result<(i64, i64)> {
        Ok((
            self.conn.query_row("SELECT COUNT(*) FROM clips", [], |r| r.get(0))?,
            self.conn.query_row("SELECT COUNT(*) FROM copy_events", [], |r| r.get(0))?,
        ))
    }

    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        self.conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0))
            .optional()
            .map_err(Into::into)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn range(&self) -> Range {
        self.setting("range")
            .ok()
            .flatten()
            .and_then(|s| Range::parse(&s))
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400_000;

    fn text(s: &str) -> Payload {
        Payload::Text { text: s.into(), html: None }
    }

    #[test]
    fn every_copy_is_logged_and_duplicates_share_a_clip() {
        let mut s = Store::open_in_memory().unwrap();
        let a = s.record(&text("salom"), None, Some("notepad.exe"), 1_000).unwrap();
        let b = s.record(&text("dunyo"), None, None, 2_000).unwrap();
        let a2 = s.record(&text("salom"), None, None, 3_000).unwrap();
        assert_eq!(a, a2);
        assert_ne!(a, b);
        assert_eq!(s.counts().unwrap(), (2, 3));
        let list = s.list(&Range::WindowsLike, "", 3_000).unwrap();
        assert_eq!(list[0].text, "salom");
        assert_eq!(list[0].copy_count, 2);
    }

    #[test]
    fn stores_images_and_files() {
        let mut s = Store::open_in_memory().unwrap();
        let img = Payload::Image { png: vec![1, 2, 3], width: 10, height: 20 };
        let id = s.record(&img, Some(&[9]), None, 1).unwrap();
        assert_eq!(s.payload(id).unwrap().unwrap(), img);
        let files = Payload::Files(vec!["C:\\a.txt".into(), "C:\\b.txt".into()]);
        let id = s.record(&files, None, None, 2).unwrap();
        assert_eq!(s.payload(id).unwrap().unwrap(), files);
    }

    #[test]
    fn windows_like_shows_last_25_plus_pinned() {
        let mut s = Store::open_in_memory().unwrap();
        let first = s.record(&text("0"), None, None, 0).unwrap();
        s.set_pinned(first, true).unwrap();
        for i in 1..40 {
            s.record(&text(&i.to_string()), None, None, i).unwrap();
        }
        let list = s.list(&Range::WindowsLike, "", 100).unwrap();
        assert_eq!(list.len(), 26);
        assert!(list[0].pinned);
        assert_eq!(list[1].text, "39");
    }

    #[test]
    fn day_ranges_and_custom_ranges_filter_by_copy_time() {
        let mut s = Store::open_in_memory().unwrap();
        let now = 100 * DAY;
        s.record(&text("old"), None, None, now - 4 * DAY).unwrap();
        s.record(&text("new"), None, None, now - DAY / 2).unwrap();
        assert_eq!(s.list(&Range::Days(1), "", now).unwrap().len(), 1);
        assert_eq!(s.list(&Range::Days(5), "", now).unwrap().len(), 2);
        let custom = Range::Custom { from_ms: now - 5 * DAY, to_ms: now - 3 * DAY };
        let list = s.list(&custom, "", now).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].text, "old");
    }

    #[test]
    fn search_covers_all_history() {
        let mut s = Store::open_in_memory().unwrap();
        s.record(&text("very old 100%"), None, None, 0).unwrap();
        s.record(&text("other"), None, None, 99 * DAY).unwrap();
        assert_eq!(s.list(&Range::Days(1), "100%", 100 * DAY).unwrap().len(), 1);
        assert_eq!(s.list(&Range::Days(1), "zzz", 100 * DAY).unwrap().len(), 0);
    }

    #[test]
    fn delete_and_settings() {
        let mut s = Store::open_in_memory().unwrap();
        let id = s.record(&text("secret"), None, None, 0).unwrap();
        s.delete(id).unwrap();
        assert_eq!(s.counts().unwrap(), (0, 0));
        assert_eq!(s.range(), Range::WindowsLike);
        s.set_setting("range", &Range::Days(3).to_string()).unwrap();
        assert_eq!(s.range(), Range::Days(3));
    }
}
