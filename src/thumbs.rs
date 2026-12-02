//! Small PNG previews for image items, so the popup never decodes full images.

use std::io::Cursor;

/// Max preview size in pixels (rows are ~70px tall; 2x for high-DPI screens).
const MAX_W: u32 = 640;
const MAX_H: u32 = 140;

pub fn make_thumb(png: &[u8]) -> Option<Vec<u8>> {
    let img = image::load_from_memory(png).ok()?;
    let thumb = if img.width() > MAX_W || img.height() > MAX_H { img.thumbnail(MAX_W, MAX_H) } else { img };
    let mut out = Vec::new();
    thumb.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png).ok()?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrinks_big_images() {
        let big = image::RgbaImage::from_pixel(2000, 1000, image::Rgba([1, 2, 3, 255]));
        let mut png = Vec::new();
        big.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let t = image::load_from_memory(&make_thumb(&png).unwrap()).unwrap();
        assert!(t.width() <= MAX_W && t.height() <= MAX_H);
    }
}
