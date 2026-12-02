//! Where the popup opens.
//!
//! 1. Where the user last dragged it, if they did (kept on screen).
//! 2. Otherwise next to the text caret, like the native Win+V panel.
//! 3. No caret (desktop, apps that hide it): the bottom-right corner of the
//!    screen, just above the taskbar.

/// Screen rectangle in physical pixels (a monitor's work area).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// Gap between the popup and the caret / screen edge, in physical pixels.
pub struct Placement {
    pub size: (i32, i32),
    pub margin: i32,
}

impl Placement {
    /// `area_of(x, y)` returns the work area of the monitor containing that point.
    pub fn position(
        &self,
        saved: Option<(i32, i32)>,
        caret: Option<(i32, i32)>,
        cursor: (i32, i32),
        area_of: impl Fn(i32, i32) -> Area,
    ) -> (i32, i32) {
        let (w, h) = self.size;
        let m = self.margin;
        if let Some((x, y)) = saved {
            return self.clamp((x, y), area_of(x + w / 2, y + h / 2));
        }
        if let Some((x, y)) = caret {
            let a = area_of(x, y);
            // Below the caret line, or above it when there is no room.
            let py = if y + m + h <= a.bottom { y + m } else { y - h - 3 * m };
            return self.clamp((x, py), a);
        }
        let a = area_of(cursor.0, cursor.1);
        (a.right - w - m, a.bottom - h - m)
    }

    fn clamp(&self, (x, y): (i32, i32), a: Area) -> (i32, i32) {
        let (w, h) = self.size;
        (x.min(a.right - w).max(a.left), y.min(a.bottom - h).max(a.top))
    }
}

/// Saved position as stored in the settings table: "x,y".
pub fn parse(s: &str) -> Option<(i32, i32)> {
    let (x, y) = s.split_once(',')?;
    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}

pub fn format((x, y): (i32, i32)) -> String {
    format!("{x},{y}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Area = Area { left: 0, top: 0, right: 1920, bottom: 1040 };
    const P: Placement = Placement { size: (420, 600), margin: 8 };

    fn screen(_: i32, _: i32) -> Area {
        SCREEN
    }

    #[test]
    fn no_caret_opens_bottom_right_above_taskbar() {
        assert_eq!(P.position(None, None, (100, 100), screen), (1920 - 420 - 8, 1040 - 600 - 8));
    }

    #[test]
    fn caret_opens_below_or_above_it() {
        assert_eq!(P.position(None, Some((300, 200)), (0, 0), screen), (300, 208));
        // Near the bottom: above the caret instead.
        assert_eq!(P.position(None, Some((300, 900)), (0, 0), screen), (300, 900 - 600 - 24));
        // Near the right edge: pulled back on screen.
        assert_eq!(P.position(None, Some((1900, 200)), (0, 0), screen).0, 1920 - 420);
    }

    #[test]
    fn saved_position_wins_and_stays_on_screen() {
        assert_eq!(P.position(Some((500, 300)), Some((10, 10)), (0, 0), screen), (500, 300));
        // A monitor that was unplugged: pulled back onto the remaining one.
        assert_eq!(P.position(Some((5000, 3000)), None, (0, 0), screen), (1500, 440));
    }

    #[test]
    fn saved_format_round_trips() {
        assert_eq!(parse(&format((-1280, 45))), Some((-1280, 45)));
        assert_eq!(parse(""), None);
        assert_eq!(parse("1,x"), None);
    }
}
