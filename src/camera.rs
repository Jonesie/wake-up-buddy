//! Webcam access: find the camera by name and grab short bursts.

use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum CameraError {
    #[error("no camera named {0:?} found")]
    NotFound(String),
    #[error("camera error: {0}")]
    Io(String),
}

pub struct Frame {
    pub rgb: image::RgbImage,
}

/// Find the capture device whose V4L2 name contains `name`.
pub fn find_camera(name: &str) -> Result<PathBuf, CameraError> {
    let mut found: Vec<(u32, PathBuf)> = Vec::new();
    let entries = std::fs::read_dir("/sys/class/video4linux").map_err(|_| CameraError::NotFound(name.into()))?;
    for e in entries.flatten() {
        let dir = e.path();
        let dev_name = std::fs::read_to_string(dir.join("name")).unwrap_or_default();
        let index = std::fs::read_to_string(dir.join("index")).unwrap_or_default();
        if !dev_name.contains(name) || index.trim() != "0" {
            continue;
        }
        let file = e.file_name().to_string_lossy().to_string();
        if let Some(n) = file.strip_prefix("video").and_then(|n| n.parse().ok()) {
            found.push((n, PathBuf::from("/dev").join(&file)));
        }
    }
    found.sort();
    found.into_iter().next().map(|(_, p)| p).ok_or_else(|| CameraError::NotFound(name.into()))
}

const WARMUP_FRAMES: usize = 5;

/// Open the camera, grab `frames` frames spread over `span`, close it.
pub fn grab_burst(dev: &Path, frames: usize, span: Duration) -> Result<Vec<Frame>, CameraError> {
    use v4l::io::traits::CaptureStream;
    use v4l::video::Capture;
    let io = |e: std::io::Error| CameraError::Io(e.to_string());
    let device = v4l::Device::with_path(dev).map_err(io)?;
    let mut fmt = device.format().map_err(io)?;
    fmt.width = 1920;
    fmt.height = 1080;
    fmt.fourcc = v4l::FourCC::new(b"MJPG");
    let fmt = device.set_format(&fmt).map_err(io)?;
    if &fmt.fourcc.repr != b"MJPG" {
        return Err(CameraError::Io(format!("camera refused MJPG (got {})", fmt.fourcc)));
    }
    let mut stream = v4l::io::mmap::Stream::with_buffers(&device, v4l::buffer::Type::VideoCapture, 4).map_err(io)?;
    // A stalled camera must not freeze the watcher (it holds the idle inhibit).
    stream.set_timeout(Duration::from_secs(3));
    for _ in 0..WARMUP_FRAMES {
        stream.next().map_err(io)?;
    }
    let gap = if frames > 1 { span / (frames as u32 - 1) } else { Duration::ZERO };
    let mut out = Vec::with_capacity(frames);
    let mut next_at = std::time::Instant::now();
    while out.len() < frames {
        let (buf, meta) = stream.next().map_err(io)?;
        if std::time::Instant::now() < next_at {
            continue;
        }
        let data = &buf[..meta.bytesused as usize];
        let img = image::load_from_memory_with_format(data, image::ImageFormat::Jpeg)
            .map_err(|e| CameraError::Io(format!("bad frame: {e}")))?;
        out.push(Frame { rgb: img.to_rgb8() });
        next_at += gap;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_camera_missing_name_errors() {
        assert!(matches!(find_camera("NoSuchCam-xyz"), Err(CameraError::NotFound(_))));
    }

    #[test]
    fn grab_burst_bad_device_errors() {
        let r = grab_burst(Path::new("/dev/nonexistent"), 5, Duration::from_secs(1));
        assert!(matches!(r, Err(CameraError::Io(_))));
    }
}
