//! How the desktop window and the running watcher talk: the watcher writes
//! its status to a small file, and picks up config.toml when it changes.

use crate::config::{load_config, Config};
use crate::watcher::Status;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The watcher rewrites the file at least this often; older means not running.
pub const STATUS_FRESH: Duration = Duration::from_secs(120);

pub fn status_path() -> PathBuf {
    crate::metrics::default_dir().join("status")
}

pub fn write_status(path: &Path, s: Status) {
    let text = match s {
        Status::Watching => "watching",
        Status::Away => "away",
        Status::Paused => "paused",
        Status::OffHours => "off_hours",
    };
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, path)).is_err() {
        eprintln!("status: can't write {}", path.display());
    }
}

/// None when the watcher isn't running (no file, or not updated lately).
pub fn read_status(path: &Path, now: SystemTime) -> Option<Status> {
    let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
    if now.duration_since(modified).unwrap_or_default() > STATUS_FRESH {
        return None;
    }
    match std::fs::read_to_string(path).ok()?.trim() {
        "watching" => Some(Status::Watching),
        "away" => Some(Status::Away),
        "paused" => Some(Status::Paused),
        "off_hours" => Some(Status::OffHours),
        _ => None,
    }
}

pub fn live_path() -> PathBuf {
    crate::metrics::default_dir().join("live.json")
}

pub fn write_live(path: &Path, l: &crate::detector::Live) {
    let tmp = path.with_extension("tmp");
    let ok = serde_json::to_vec(l).ok().is_some_and(|b| std::fs::write(&tmp, b).and_then(|_| std::fs::rename(&tmp, path)).is_ok());
    if !ok {
        eprintln!("live: can't write {}", path.display());
    }
}

/// The last check and how long ago it was written.
pub fn read_live(path: &Path, now: SystemTime) -> Option<(crate::detector::Live, Duration)> {
    let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
    let l = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    Some((l, now.duration_since(modified).unwrap_or_default()))
}

fn pause_path() -> PathBuf {
    crate::metrics::default_dir().join("pause-request")
}

/// Debug speech is on while this file exists. The app removes it when it
/// starts, so the setting never outlives a restart.
pub fn debug_speech_path() -> PathBuf {
    crate::metrics::default_dir().join("debug-speech")
}

pub fn set_debug_speech(path: &Path, on: bool) {
    if on {
        if let Some(d) = path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(path, "");
    } else {
        let _ = std::fs::remove_file(path);
    }
}

pub fn debug_speech_on(path: &Path) -> bool {
    path.exists()
}

/// Ask the running watcher to pause for `d` (zero = resume now).
pub fn request_pause(d: Duration) {
    let until = SystemTime::now() + d;
    let secs = until.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs();
    let p = pause_path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(p, secs.to_string());
}

/// Notices pause requests from other processes (training).
pub struct PauseWatcher {
    path: PathBuf,
    seen: Option<SystemTime>,
}

impl PauseWatcher {
    pub fn new() -> Self {
        Self::at(pause_path())
    }
    fn at(path: PathBuf) -> Self {
        let seen = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        Self { path, seen }
    }
    /// Once per new request: Some(how long to pause), zero meaning resume.
    pub fn changed(&mut self, now: SystemTime) -> Option<Duration> {
        let m = std::fs::metadata(&self.path).and_then(|m| m.modified()).ok()?;
        if self.seen == Some(m) {
            return None;
        }
        self.seen = Some(m);
        let until: u64 = std::fs::read_to_string(&self.path).ok()?.trim().parse().ok()?;
        let until = SystemTime::UNIX_EPOCH + Duration::from_secs(until);
        Some(until.duration_since(now).unwrap_or_default())
    }
}

/// Notices when config.toml is saved (e.g. from the window).
pub struct ConfigWatcher {
    path: PathBuf,
    seen: Option<SystemTime>,
}

impl ConfigWatcher {
    pub fn new(path: &Path) -> Self {
        let seen = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        Self { path: path.to_path_buf(), seen }
    }

    /// The new config, once per change. A file that doesn't parse is skipped.
    pub fn changed(&mut self) -> Option<Config> {
        let m = std::fs::metadata(&self.path).and_then(|m| m.modified()).ok()?;
        if self.seen == Some(m) {
            return None;
        }
        self.seen = Some(m);
        match load_config(&self.path) {
            Ok(c) => Some(c),
            Err(e) => {
                eprintln!("config: ignoring {}: {e}", self.path.display());
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_speech_flag_on_and_off() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("sub/debug-speech");
        assert!(!debug_speech_on(&p));
        set_debug_speech(&p, true);
        assert!(debug_speech_on(&p));
        set_debug_speech(&p, false);
        assert!(!debug_speech_on(&p));
    }
    use crate::config::{save_config, Config};
    use crate::watcher::Status;
    use std::time::{Duration, SystemTime};

    #[test]
    fn pause_requests_seen_once_each() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("pause-request");
        let mut w = PauseWatcher::at(p.clone());
        let now = SystemTime::now();
        assert_eq!(w.changed(now), None, "no request yet");
        let in_2m = now.duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs() + 120;
        std::fs::write(&p, in_2m.to_string()).unwrap();
        let d = w.changed(now).unwrap();
        assert!(d > Duration::from_secs(115) && d <= Duration::from_secs(120), "{d:?}");
        assert_eq!(w.changed(now), None, "same request only once");
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&p, "0").unwrap();
        assert_eq!(w.changed(now), Some(Duration::ZERO), "past time means resume");
    }

    #[test]
    fn live_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("live.json");
        assert!(read_live(&p, SystemTime::now()).is_none());
        let l = crate::detector::Live { pitch: Some(-28.0), slump_count: 2, checked_at: "14:30:00".into(), ..Default::default() };
        write_live(&p, &l);
        let (back, age) = read_live(&p, SystemTime::now()).unwrap();
        assert_eq!(back, l);
        assert!(age < Duration::from_secs(5));
    }

    #[test]
    fn status_round_trip_and_staleness() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("status");
        assert_eq!(read_status(&p, SystemTime::now()), None, "not running");
        write_status(&p, Status::Paused);
        assert_eq!(read_status(&p, SystemTime::now()), Some(Status::Paused));
        let later = SystemTime::now() + Duration::from_secs(600);
        assert_eq!(read_status(&p, later), None, "stale file means not running");
    }

    #[test]
    fn config_watcher_reports_changes_once() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("config.toml");
        let mut w = ConfigWatcher::new(&p);
        assert!(w.changed().is_none(), "no file yet");
        save_config(&Config { interval_s: 20.0, ..Config::default() }, &p).unwrap();
        assert_eq!(w.changed().unwrap().interval_s, 20.0);
        assert!(w.changed().is_none(), "reported once");
        std::thread::sleep(Duration::from_millis(20));
        save_config(&Config { interval_s: 40.0, ..Config::default() }, &p).unwrap();
        assert_eq!(w.changed().unwrap().interval_s, 40.0);
    }

    #[test]
    fn broken_config_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("config.toml");
        let mut w = ConfigWatcher::new(&p);
        std::fs::write(&p, "interval_s = \"oops\"").unwrap();
        assert!(w.changed().is_none());
    }
}
