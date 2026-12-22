//! The optional one-per-alarm photo.

use crate::camera::Frame;
use chrono::NaiveDateTime;
use std::path::{Path, PathBuf};

/// Save one frame as `YYYY-MM-DD_HHMMSS.jpg` in `dir` (created if missing).
pub fn save_snapshot(f: &Frame, dir: &Path, ts: NaiveDateTime) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(ts.format("%Y-%m-%d_%H%M%S.jpg").to_string());
    let file = std::fs::File::create(&path)?;
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(std::io::BufWriter::new(file), 90);
    enc.encode_image(&f.rgb).map_err(std::io::Error::other)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::Frame;
    use chrono::NaiveDate;

    #[test]
    fn saves_named_jpeg_and_creates_folder() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("a/b");
        let ts = NaiveDate::from_ymd_opt(2026, 12, 22).unwrap().and_hms_opt(13, 5, 9).unwrap();
        let f = Frame { rgb: image::RgbImage::from_pixel(64, 48, image::Rgb([10, 200, 30])) };
        let p = save_snapshot(&f, &sub, ts).unwrap();
        assert_eq!(p, sub.join("2026-12-22_130509.jpg"));
        let back = image::open(&p).unwrap().to_rgb8();
        assert!(back.get_pixel(5, 5).0[1] > 180);
    }

    #[test]
    fn unwritable_folder_errors() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("not-a-dir");
        std::fs::write(&file, "x").unwrap();
        let f = Frame { rgb: image::RgbImage::new(8, 8) };
        let ts = NaiveDate::from_ymd_opt(2026, 12, 22).unwrap().and_hms_opt(13, 0, 0).unwrap();
        assert!(save_snapshot(&f, &file, ts).is_err());
    }
}
