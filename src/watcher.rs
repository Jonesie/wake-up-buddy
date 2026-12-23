//! The watch loop: grab a burst, judge it, hold/release resources, ring.

use crate::alarm::{Alarm, Dismissed};
use crate::audio::Sound;
use crate::camera::{CameraError, Frame};
use crate::config::Config;
use crate::detector::{Action, Detector, Trigger, Verdict};
use crate::face::{Analyser, FaceReading};
use crate::inhibit::Inhibit;
use crate::metrics::Metrics;
use chrono::NaiveDateTime;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub trait Camera {
    fn grab(&mut self, n: usize, span: Duration) -> Result<Vec<Frame>, CameraError>;
}

/// The real webcam, opened per burst.
pub struct RealCamera {
    pub name: String,
    dev: Option<PathBuf>,
}

impl RealCamera {
    pub fn new(name: &str) -> Self {
        Self { name: name.into(), dev: None }
    }
}

impl Camera for RealCamera {
    fn grab(&mut self, n: usize, span: Duration) -> Result<Vec<Frame>, CameraError> {
        if self.dev.is_none() {
            self.dev = Some(crate::camera::find_camera(&self.name)?);
        }
        let dev = self.dev.clone().expect("set above");
        let r = crate::camera::grab_burst(&dev, n, span);
        if r.is_err() {
            self.dev = None; // unplugged/replugged: look it up again next time
        }
        r
    }
}

pub trait AlarmRunner {
    fn run(&self, cfg: &Config, sound: &mut dyn Sound, still_asleep: &mut dyn FnMut() -> bool, clock: &dyn Fn() -> f64, sleep: &dyn Fn(Duration)) -> Dismissed;
    /// Why the flash failed during the last run, if it did.
    fn take_overlay_error(&self) -> Option<String> {
        None
    }
}

impl AlarmRunner for Alarm {
    fn run(&self, cfg: &Config, sound: &mut dyn Sound, still_asleep: &mut dyn FnMut() -> bool, clock: &dyn Fn() -> f64, sleep: &dyn Fn(Duration)) -> Dismissed {
        Alarm::run(self, cfg, sound, still_asleep, clock, sleep)
    }
    fn take_overlay_error(&self) -> Option<String> {
        Alarm::take_overlay_error(self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum Status {
    Watching,
    Away,
    Paused,
    /// Outside work hours: not watching.
    OffHours,
}

#[derive(Default)]
struct Control {
    status: Option<Status>,
    cfg: Option<Config>,
    pending_cfg: bool,
    live: Option<crate::detector::Live>,
    pause_for: Option<Duration>,
    resume: bool,
    speak: Option<bool>,
    stop: bool,
}

/// Thread-safe remote control for the watcher (tray, window).
#[derive(Clone, Default)]
pub struct Handle(Arc<Mutex<Control>>);

impl Handle {
    pub fn new() -> Self {
        Self::default()
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, Control> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn status(&self) -> Status {
        self.lock().status.unwrap_or(Status::Away)
    }
    pub fn pause(&self, d: Duration) {
        let mut c = self.lock();
        c.pause_for = Some(d);
        c.resume = false;
        c.status = Some(Status::Paused);
    }
    pub fn resume(&self) {
        let mut c = self.lock();
        c.resume = true;
        c.pause_for = None;
    }
    pub fn update_config(&self, cfg: Config) {
        let mut c = self.lock();
        c.cfg = Some(cfg);
        c.pending_cfg = true;
    }
    /// Debug speech on or off (not part of the saved settings).
    pub fn set_speak_tracking(&self, on: bool) {
        self.lock().speak = Some(on);
    }
    pub fn stop(&self) {
        self.lock().stop = true;
    }
    /// What the latest check saw, once per check.
    pub fn take_live(&self) -> Option<crate::detector::Live> {
        self.lock().live.take()
    }
    fn wants_attention(&self) -> bool {
        let c = self.lock();
        c.stop || c.pending_cfg || c.pause_for.is_some() || c.resume
    }
}

pub struct Deps {
    pub camera: Box<dyn Camera>,
    pub analyser: Box<dyn Analyser>,
    pub alarm: Box<dyn AlarmRunner>,
    pub sound: Box<dyn Sound>,
    pub inhibit: Box<dyn Inhibit>,
    pub metrics: Arc<Metrics>,
    /// Monotonic seconds.
    pub clock: Box<dyn Fn() -> f64>,
    pub wall: Box<dyn Fn() -> NaiveDateTime>,
    pub sleep: Box<dyn Fn(Duration)>,
    /// Keyboard or mouse used on this machine lately.
    pub input_recent: Box<dyn Fn() -> bool>,
}

pub struct Watcher {
    cfg: Config,
    detector: Detector,
    d: Deps,
    handle: Handle,
    pause_until: Option<f64>,
    /// Last tracking state said out loud (debug speech).
    last_said: Option<String>,
}

/// Quiet time between the camera click and the alarm.
const SHUTTER_GAP: Duration = Duration::from_millis(600);

/// How a check is said out loud when debug speech is on.
pub fn tracking_words(v: Verdict, slump_count: u32, slump_checks: u32) -> String {
    match v {
        Verdict::Away => "No face".into(),
        Verdict::Awake => "Awake".into(),
        Verdict::Suspicious => "Eyes closing".into(),
        Verdict::Doubtful => format!("Head down, {} of {slump_checks}", slump_count.max(1)),
    }
}

fn median(mut v: Vec<f32>) -> Option<f32> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    Some(v[v.len() / 2])
}

fn analyse_all(a: &mut dyn Analyser, frames: &[Frame]) -> Vec<Option<FaceReading>> {
    frames.iter().map(|f| a.analyse(f)).collect()
}

impl Watcher {
    pub fn new(cfg: Config, d: Deps, handle: Handle) -> Self {
        {
            let mut c = handle.lock();
            c.cfg = Some(cfg.clone());
            c.status = Some(Status::Away);
        }
        Self { detector: Detector::new(cfg.clone()), cfg, d, handle, pause_until: None, last_said: None }
    }

    #[cfg(test)]
    pub fn handle(&self) -> Handle {
        self.handle.clone()
    }

    fn set_status(&self, s: Status) {
        self.handle.lock().status = Some(s);
    }

    fn release_all(&mut self) {
        self.d.inhibit.release();
        self.d.sound.stop_keepalive();
    }

    fn apply_control(&mut self) {
        let (cfg, pause_for, resume, speak) = {
            let mut c = self.handle.lock();
            let cfg = if c.pending_cfg { c.cfg.clone() } else { None };
            c.pending_cfg = false;
            (cfg, c.pause_for.take(), std::mem::take(&mut c.resume), c.speak)
        };
        if let Some(mut cfg) = cfg {
            cfg.speak_tracking = self.cfg.speak_tracking; // not a saved setting: keep it
            if cfg.audio_device != self.cfg.audio_device {
                self.d.sound.set_device(&cfg.audio_device);
            }
            self.detector.set_config(cfg.clone());
            self.cfg = cfg;
            if !self.cfg.keepalive_enabled {
                self.d.sound.stop_keepalive();
            }
        }
        if let Some(on) = speak {
            self.cfg.speak_tracking = on;
        }
        let wall = (self.d.wall)();
        if let Some(p) = pause_for {
            self.pause_until = Some((self.d.clock)() + p.as_secs_f64());
            self.d.metrics.record_event(wall, "paused", &format!("{}s", p.as_secs()));
        }
        if resume && self.pause_until.take().is_some() {
            self.d.metrics.record_event(wall, "resumed", "");
        }
    }

    /// One burst. Returns how long to wait before the next.
    pub fn step(&mut self) -> Duration {
        self.apply_control();
        let now = (self.d.clock)();
        if let Some(until) = self.pause_until {
            if now < until {
                self.release_all();
                self.set_status(Status::Paused);
                return Duration::from_secs_f64((until - now).min(60.0));
            }
            self.pause_until = None;
            self.d.metrics.record_event((self.d.wall)(), "resumed", "");
        }
        if !crate::config::in_work_hours(&self.cfg, (self.d.wall)().time()) {
            self.release_all();
            self.set_status(Status::OffHours);
            return Duration::from_secs(60);
        }
        let interval = self.detector.next_interval((self.d.wall)());
        let frames = match self.d.camera.grab(self.cfg.burst_frames, Duration::from_secs_f32(self.cfg.burst_span_s)) {
            Ok(f) => f,
            Err(e) => {
                self.d.metrics.record_event((self.d.wall)(), "camera_error", &e.to_string());
                self.release_all();
                self.set_status(Status::Away);
                return Duration::from_secs_f32(self.cfg.interval_s);
            }
        };
        let readings = analyse_all(self.d.analyser.as_mut(), &frames);
        self.detector.note_input((self.d.input_recent)());
        let (verdict, action) = self.detector.on_burst((self.d.clock)(), &readings);
        let faces: Vec<FaceReading> = readings.iter().flatten().copied().collect();
        self.d.metrics.record_check(
            (self.d.wall)(),
            verdict,
            median(faces.iter().map(|f| f.ear).collect()),
            median(faces.iter().map(|f| f.pitch_deg).collect()),
            interval,
        );
        if verdict == Verdict::Away {
            self.release_all();
            self.set_status(Status::Away);
        } else {
            self.d.inhibit.hold();
            if self.cfg.keepalive_enabled {
                self.d.sound.start_keepalive();
            } else {
                self.d.sound.stop_keepalive();
            }
            self.set_status(Status::Watching);
        }
        let next = self.detector.next_interval((self.d.wall)());
        let mut live = self.detector.live().clone();
        live.next_check_s = next;
        live.checked_at = (self.d.wall)().format("%H:%M:%S").to_string();
        if self.cfg.speak_tracking {
            let words = tracking_words(verdict, live.slump_count, self.cfg.slump_checks);
            if self.last_said.as_deref() != Some(words.as_str()) {
                self.d.sound.announce(&self.cfg.voice, &words);
                self.last_said = Some(words);
            }
        } else {
            self.last_said = None;
        }
        self.handle.lock().live = Some(live);
        if let Action::Alarm(trigger) = action {
            self.ring(trigger, &frames, &readings);
        }
        Duration::from_secs_f32(next)
    }

    /// The frame that looks most asleep: lowest EAR, or the middle frame if no face.
    fn pick_photo<'a>(frames: &'a [Frame], readings: &[Option<FaceReading>]) -> Option<&'a Frame> {
        readings
            .iter()
            .enumerate()
            .filter_map(|(i, r)| r.map(|r| (i, r.ear)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| &frames[i])
            .or_else(|| frames.get(frames.len() / 2))
    }

    fn ring(&mut self, trigger: Trigger, frames: &[Frame], readings: &[Option<FaceReading>]) {
        let ts = (self.d.wall)();
        let mut photo = None;
        if self.cfg.snapshots_enabled
            && let Some(f) = Self::pick_photo(frames, readings) {
                match crate::snapshot::save_snapshot(f, &self.cfg.snapshot_dir, ts) {
                    Ok(p) => {
                        if self.cfg.shutter_enabled {
                            self.d.sound.shutter();
                            // Let the click finish before the alarm, or it's lost in it.
                            (self.d.sleep)(SHUTTER_GAP);
                        }
                        photo = p.file_name().map(|n| n.to_string_lossy().to_string());
                    }
                    Err(e) => self.d.metrics.record_event(ts, "snapshot_error", &e.to_string()),
                }
            }
        let cfg = self.cfg.clone();
        let Deps { camera, analyser, alarm, sound, clock, sleep, .. } = &mut self.d;
        let detector = &self.detector;
        let start = clock();
        let mut awake_since: Option<f64> = None;
        let mut still_asleep = || {
            let r = match camera.grab(3, Duration::from_millis(500)) {
                Ok(f) => analyse_all(analyser.as_mut(), &f),
                Err(_) => return true,
            };
            if detector.is_awake(&r) {
                let t = clock();
                let since = *awake_since.get_or_insert(t);
                t - since < cfg.dismiss_awake_s as f64
            } else {
                awake_since = None;
                true
            }
        };
        let dismissed = alarm.run(&cfg, sound.as_mut(), &mut still_asleep, clock.as_ref(), sleep.as_ref());
        let took = (clock() - start) as f32;
        if let Some(e) = alarm.take_overlay_error() {
            self.d.metrics.record_event(ts, "overlay_error", &e);
        }
        self.d.metrics.record_alarm(ts, trigger, &dismissed, took, photo.as_deref());
    }

    /// Run until the handle says stop. Sleeps in short slices so pause,
    /// resume and settings changes take effect within a second.
    pub fn run_forever(&mut self) {
        self.d.metrics.record_event((self.d.wall)(), "started", "");
        while !self.handle.lock().stop {
            let wait = self.step();
            let until = (self.d.clock)() + wait.as_secs_f64();
            while (self.d.clock)() < until && !self.handle.wants_attention() {
                (self.d.sleep)(Duration::from_millis(250));
            }
        }
        self.release_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alarm::Dismissed;
    use crate::audio::Sound;
    use crate::camera::{CameraError, Frame};
    use crate::config::Config;
    use crate::face::{Analyser, FaceReading};
    use crate::inhibit::Inhibit;
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::rc::Rc;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    /// What the fakes saw, shared with the test.
    #[derive(Default)]
    struct Seen {
        keepalive: bool,
        device: Option<String>,
        alarms: u32,
        shutters: u32,
        said: Vec<String>,
    }
    type S = Rc<RefCell<Seen>>;

    /// Frames are tagged by their red channel; the fake analyser maps tag → reading.
    struct FakeCamera(VecDeque<Result<Vec<u8>, ()>>);
    impl Camera for FakeCamera {
        fn grab(&mut self, n: usize, _span: Duration) -> Result<Vec<Frame>, CameraError> {
            match self.0.pop_front() {
                Some(Ok(tags)) => Ok(tags.into_iter().map(|t| Frame { rgb: image::RgbImage::from_pixel(32, 24, image::Rgb([t, 0, 0])) }).collect()),
                Some(Err(())) => Err(CameraError::Io("busy".into())),
                None => Ok(vec![10; n].into_iter().map(|t| Frame { rgb: image::RgbImage::from_pixel(32, 24, image::Rgb([t, 0, 0])) }).collect()),
            }
        }
    }
    struct FakeAnalyser;
    impl Analyser for FakeAnalyser {
        fn analyse(&mut self, f: &Frame) -> Option<FaceReading> {
            let tag = f.rgb.get_pixel(0, 0).0[0];
            match tag {
                0 => None,
                10 => Some(FaceReading { ear: 0.30, pitch_deg: 0.0, nose: (0.5, 0.5), eye_dist: 0.1 }),
                // 100..=199: closed eyes; lower tag = more closed
                t => Some(FaceReading { ear: t as f32 / 1000.0, pitch_deg: 0.0, nose: (0.5, 0.5), eye_dist: 0.1 }),
            }
        }
    }
    struct FakeSound(S);
    impl Sound for FakeSound {
        fn start_keepalive(&mut self) {
            self.0.borrow_mut().keepalive = true;
        }
        fn stop_keepalive(&mut self) {
            self.0.borrow_mut().keepalive = false;
        }
        fn start_alarm(&mut self, _: crate::config::AlarmSound) {}
        fn stop_alarm(&mut self) {}
        fn set_device(&mut self, d: &str) {
            self.0.borrow_mut().device = Some(d.to_string());
        }
        fn shutter(&mut self) {
            let mut s = self.0.borrow_mut();
            assert_eq!(s.alarms, 0, "the click comes before the alarm");
            s.shutters += 1;
        }
        fn announce(&mut self, _voice: &str, text: &str) {
            self.0.borrow_mut().said.push(text.to_string());
        }
    }
    struct FakeInhibit(Arc<Mutex<bool>>);
    impl Inhibit for FakeInhibit {
        fn hold(&mut self) {
            *self.0.lock().unwrap() = true;
        }
        fn release(&mut self) {
            *self.0.lock().unwrap() = false;
        }
    }
    struct FakeAlarm(S);
    impl AlarmRunner for FakeAlarm {
        fn run(&self, _: &Config, _: &mut dyn Sound, still_asleep: &mut dyn FnMut() -> bool, _: &dyn Fn() -> f64, _: &dyn Fn(Duration)) -> Dismissed {
            self.0.borrow_mut().alarms += 1;
            while still_asleep() {}
            Dismissed::Awake
        }
        fn take_overlay_error(&self) -> Option<String> {
            Some("overlay exited with status 3".into())
        }
    }

    struct Rig {
        w: Watcher,
        seen: S,
        inhibited: Arc<Mutex<bool>>,
        clock: Rc<Cell<f64>>,
        metrics_dir: tempfile::TempDir,
    }

    fn rig(cfg: Config, bursts: Vec<Result<Vec<u8>, ()>>) -> Rig {
        let seen: S = Rc::default();
        let inhibited = Arc::new(Mutex::new(false));
        let clock = Rc::new(Cell::new(1000.0));
        let metrics_dir = tempfile::tempdir().unwrap();
        let c2 = clock.clone();
        let deps = Deps {
            camera: Box::new(FakeCamera(bursts.into())),
            analyser: Box::new(FakeAnalyser),
            alarm: Box::new(FakeAlarm(seen.clone())),
            sound: Box::new(FakeSound(seen.clone())),
            inhibit: Box::new(FakeInhibit(inhibited.clone())),
            metrics: Arc::new(crate::metrics::Metrics::open(metrics_dir.path()).unwrap()),
            clock: Box::new(move || {
                c2.set(c2.get() + 0.5); // time passes as the fakes are used
                c2.get()
            }),
            wall: Box::new(|| chrono::NaiveDate::from_ymd_opt(2026, 12, 22).unwrap().and_hms_opt(10, 0, 0).unwrap()),
            sleep: Box::new(|_| {}),
            input_recent: Box::new(|| false),
        };
        let w = Watcher::new(cfg, deps, Handle::new());
        Rig { w, seen, inhibited, clock, metrics_dir }
    }

    fn read(dir: &tempfile::TempDir, name: &str) -> String {
        std::fs::read_to_string(dir.path().join(name)).unwrap_or_default()
    }

    #[test]
    fn present_holds_inhibit_and_starts_keepalive() {
        let mut r = rig(Config::default(), vec![Ok(vec![10; 5])]);
        r.w.step();
        assert!(*r.inhibited.lock().unwrap());
        assert!(r.seen.borrow().keepalive);
        assert_eq!(r.w.handle().status(), Status::Watching);
    }

    #[test]
    fn away_releases_inhibit_and_keepalive() {
        let mut r = rig(Config::default(), vec![Ok(vec![10; 5]), Ok(vec![0; 5])]);
        r.w.step();
        r.w.step();
        assert!(!*r.inhibited.lock().unwrap());
        assert!(!r.seen.borrow().keepalive);
        assert_eq!(r.w.handle().status(), Status::Away);
        assert!(read(&r.metrics_dir, "checks-2026-12.csv").contains(",away,"));
    }

    #[test]
    fn alarm_runs_and_records_dismissal() {
        // awake, then two closed bursts, then awake frames for the dismissal checks
        let mut r = rig(Config::default(), vec![Ok(vec![10; 5]), Ok(vec![190; 5]), Ok(vec![190; 5])]);
        for _ in 0..3 {
            r.w.step();
        }
        assert_eq!(r.seen.borrow().alarms, 1);
        let a = read(&r.metrics_dir, "alarms.csv");
        assert!(a.contains(",eyes,awake,"), "{a}");
        assert!(read(&r.metrics_dir, "events.csv").contains("overlay_error"));
    }

    #[test]
    fn snapshot_off_saves_nothing() {
        let pics = tempfile::tempdir().unwrap();
        let cfg = Config { snapshot_dir: pics.path().join("p"), ..Config::default() };
        let mut r = rig(cfg, vec![Ok(vec![10; 5]), Ok(vec![190; 5]), Ok(vec![190; 5])]);
        for _ in 0..3 {
            r.w.step();
        }
        assert_eq!(r.seen.borrow().alarms, 1);
        assert!(!pics.path().join("p").exists());
        assert_eq!(r.seen.borrow().shutters, 0, "no photo, no click");
    }

    #[test]
    fn snapshot_on_saves_exactly_one_lowest_ear_frame() {
        let pics = tempfile::tempdir().unwrap();
        let cfg = Config { snapshots_enabled: true, snapshot_dir: pics.path().to_path_buf(), ..Config::default() };
        let mut r = rig(cfg, vec![Ok(vec![10; 5]), Ok(vec![190; 5]), Ok(vec![190, 180, 120, 170, 190])]);
        for _ in 0..3 {
            r.w.step();
        }
        let files: Vec<_> = std::fs::read_dir(pics.path()).unwrap().flatten().collect();
        assert_eq!(files.len(), 1);
        assert_eq!(r.seen.borrow().shutters, 1, "one click for the one photo");
        let img = image::open(files[0].path()).unwrap().to_rgb8();
        let red = img.get_pixel(5, 5).0[0] as i32;
        assert!((red - 120).abs() < 12, "saved the most-closed frame (tag 120), got red {red}");
        assert!(read(&r.metrics_dir, "alarms.csv").contains(".jpg"));
    }

    #[test]
    fn shutter_off_keeps_the_photo_silently() {
        let pics = tempfile::tempdir().unwrap();
        let cfg = Config { snapshots_enabled: true, shutter_enabled: false, snapshot_dir: pics.path().to_path_buf(), ..Config::default() };
        let mut r = rig(cfg, vec![Ok(vec![10; 5]), Ok(vec![190; 5]), Ok(vec![190; 5])]);
        for _ in 0..3 {
            r.w.step();
        }
        assert_eq!(std::fs::read_dir(pics.path()).unwrap().count(), 1);
        assert_eq!(r.seen.borrow().shutters, 0);
    }

    #[test]
    fn unwritable_snapshot_dir_still_alarms() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("a-file");
        std::fs::write(&file, "x").unwrap();
        let cfg = Config { snapshots_enabled: true, snapshot_dir: file, ..Config::default() };
        let mut r = rig(cfg, vec![Ok(vec![10; 5]), Ok(vec![190; 5]), Ok(vec![190; 5])]);
        for _ in 0..3 {
            r.w.step();
        }
        assert_eq!(r.seen.borrow().alarms, 1);
        assert!(read(&r.metrics_dir, "events.csv").contains("snapshot_error"));
    }

    #[test]
    fn outside_work_hours_it_does_not_watch() {
        let cfg = Config { work_start: chrono::NaiveTime::from_hms_opt(11, 0, 0).unwrap(), ..Config::default() };
        let mut r = rig(cfg, vec![Ok(vec![190; 5]), Ok(vec![190; 5])]);
        let wait = r.w.step(); // rig's wall clock says 10:00
        assert_eq!(r.w.handle().status(), Status::OffHours);
        assert!(wait <= Duration::from_secs(60));
        assert!(!*r.inhibited.lock().unwrap(), "screen may lock as usual");
        let checks = std::fs::read_dir(r.metrics_dir.path()).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("checks-"));
        assert!(!checks, "no camera check is made");
    }

    #[test]
    fn linux_typing_holds_off_the_alarm() {
        let mut r = rig(Config::default(), vec![Ok(vec![10; 5]), Ok(vec![190; 5]), Ok(vec![190; 5]), Ok(vec![190; 5])]);
        r.w.d.input_recent = Box::new(|| true);
        for _ in 0..4 {
            r.w.step();
        }
        assert_eq!(r.seen.borrow().alarms, 0);
    }

    #[test]
    fn camera_error_is_recorded_and_loop_continues() {
        let mut r = rig(Config::default(), vec![Ok(vec![10; 5]), Err(()), Ok(vec![10; 5])]);
        r.w.step();
        let wait = r.w.step();
        assert_eq!(wait, Duration::from_secs(30));
        assert!(!*r.inhibited.lock().unwrap());
        assert!(read(&r.metrics_dir, "events.csv").contains("camera_error"));
        r.w.step();
        assert!(*r.inhibited.lock().unwrap());
        assert_eq!(r.seen.borrow().alarms, 0);
    }

    #[test]
    fn pause_releases_resources_and_expires() {
        let mut r = rig(Config::default(), vec![Ok(vec![10; 5])]);
        r.w.step();
        r.w.handle().pause(Duration::from_secs(3600));
        r.w.step();
        assert_eq!(r.w.handle().status(), Status::Paused);
        assert!(!*r.inhibited.lock().unwrap());
        assert!(!r.seen.borrow().keepalive);
        r.clock.set(r.clock.get() + 3601.0);
        r.w.step();
        assert_eq!(r.w.handle().status(), Status::Watching);
        assert!(read(&r.metrics_dir, "events.csv").contains("resumed"));
    }

    #[test]
    fn debug_speech_says_each_tracking_change_once() {
        let cfg = Config { speak_tracking: true, ..Config::default() };
        let mut r = rig(cfg, vec![Ok(vec![10; 5]), Ok(vec![10; 5]), Ok(vec![0; 5]), Ok(vec![0; 5]), Ok(vec![10; 5])]);
        for _ in 0..5 {
            r.w.step();
        }
        assert_eq!(r.seen.borrow().said, ["Awake", "No face", "Awake"]);
    }

    #[test]
    fn debug_speech_switched_on_by_handle_survives_a_settings_change() {
        let mut r = rig(Config::default(), vec![Ok(vec![10; 5]), Ok(vec![0; 5]), Ok(vec![10; 5])]);
        r.w.handle().set_speak_tracking(true);
        r.w.step();
        r.w.handle().update_config(Config { alarm_message: "Hi".into(), ..Config::default() });
        r.w.step();
        r.w.handle().set_speak_tracking(false);
        r.w.step();
        assert_eq!(r.seen.borrow().said, ["Awake", "No face"]);
    }

    #[test]
    fn debug_speech_off_says_nothing() {
        let mut r = rig(Config::default(), vec![Ok(vec![10; 5]), Ok(vec![0; 5])]);
        r.w.step();
        r.w.step();
        assert!(r.seen.borrow().said.is_empty());
    }

    #[test]
    fn tracking_words_count_head_down_checks() {
        assert_eq!(tracking_words(Verdict::Doubtful, 2, 3), "Head down, 2 of 3");
        assert_eq!(tracking_words(Verdict::Doubtful, 0, 3), "Head down, 1 of 3");
        assert_eq!(tracking_words(Verdict::Suspicious, 0, 3), "Eyes closing");
        assert_eq!(tracking_words(Verdict::Away, 0, 3), "No face");
    }

    #[test]
    fn changing_the_sound_output_moves_the_sound() {
        let mut r = rig(Config::default(), vec![Ok(vec![10; 5]), Ok(vec![10; 5]), Ok(vec![10; 5])]);
        r.w.step();
        assert_eq!(r.seen.borrow().device, None);
        r.w.handle().update_config(Config { audio_device: "alsa_output.hdmi-stereo".into(), ..Config::default() });
        r.w.step();
        assert_eq!(r.seen.borrow().device.as_deref(), Some("alsa_output.hdmi-stereo"));
        r.seen.borrow_mut().device = None;
        r.w.handle().update_config(Config { audio_device: "alsa_output.hdmi-stereo".into(), alarm_message: "Hi".into(), ..Config::default() });
        r.w.step();
        assert_eq!(r.seen.borrow().device, None, "unchanged output: left alone");
    }

    #[test]
    fn disabling_keepalive_stops_it_immediately_and_it_stays_off() {
        let mut r = rig(Config::default(), vec![Ok(vec![10; 5]), Ok(vec![10; 5])]);
        r.w.step();
        assert!(r.seen.borrow().keepalive);
        r.w.handle().update_config(Config { keepalive_enabled: false, ..Config::default() });
        r.w.step();
        assert!(!r.seen.borrow().keepalive);
        r.w.step();
        assert!(!r.seen.borrow().keepalive);
    }
}
