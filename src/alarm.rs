//! Runs one alarm: flash overlay + sound until he's awake, clicks, or it times out.

use crate::audio::Sound;
use crate::config::Config;
use std::ffi::OsString;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum Dismissed {
    Awake,
    Input,
    Timeout,
}

impl Dismissed {
    pub fn as_str(&self) -> &'static str {
        match self {
            Dismissed::Awake => "awake",
            Dismissed::Input => "click",
            Dismissed::Timeout => "timeout",
        }
    }
}

pub struct Alarm {
    /// Command that shows the flash; exit 0 means he clicked or pressed a key.
    pub overlay_cmd: Vec<OsString>,
    /// Why the flash failed during the last run, if it did.
    pub overlay_error: std::cell::RefCell<Option<String>>,
}

impl Default for Alarm {
    fn default() -> Self {
        let exe = std::env::current_exe().map(OsString::from).unwrap_or_else(|_| "wake-up-buddy".into());
        Self { overlay_cmd: vec![exe, "overlay".into()], overlay_error: Default::default() }
    }
}

const POLL: Duration = Duration::from_millis(500);

impl Alarm {
    pub fn take_overlay_error(&self) -> Option<String> {
        self.overlay_error.borrow_mut().take()
    }

    fn spawn_overlay(&self, cfg: &Config) -> Option<Child> {
        let (prog, args) = self.overlay_cmd.split_first()?;
        let extra = ["--style", cfg.alarm_sound.as_str(), "--message", cfg.alarm_message.as_str()];
        match Command::new(prog).args(args).args(extra).stdin(Stdio::null()).spawn() {
            Ok(c) => Some(c),
            Err(e) => {
                eprintln!("alarm: overlay failed to start: {e}");
                *self.overlay_error.borrow_mut() = Some(format!("couldn't start: {e}"));
                None
            }
        }
    }

    /// Ring until dismissed. `still_asleep` returns false once he's been
    /// visibly awake long enough; the caller decides what that means.
    pub fn run(
        &self,
        cfg: &Config,
        sound: &mut dyn Sound,
        still_asleep: &mut dyn FnMut() -> bool,
        clock: &dyn Fn() -> f64,
        sleep: &dyn Fn(Duration),
    ) -> Dismissed {
        let start = clock();
        let mut overlay = self.spawn_overlay(cfg);
        sound.start_alarm(cfg.alarm_sound);
        let result = loop {
            if let Some(child) = overlay.as_mut() {
                match child.try_wait() {
                    Ok(Some(status)) if status.success() => break Dismissed::Input,
                    Ok(Some(status)) => {
                        // no flash (or the compositor closed it); keep ringing
                        eprintln!("alarm: overlay exited with {status}");
                        *self.overlay_error.borrow_mut() = Some(format!("exited with {status}"));
                        overlay = None;
                    }
                    Err(e) => {
                        *self.overlay_error.borrow_mut() = Some(e.to_string());
                        overlay = None;
                    }
                    Ok(None) => {}
                }
            }
            if !still_asleep() {
                break Dismissed::Awake;
            }
            if clock() - start >= cfg.alarm_max_s as f64 {
                break Dismissed::Timeout;
            }
            sleep(POLL);
        };
        if let Some(mut child) = overlay {
            let _ = child.kill();
            let _ = child.wait();
        }
        sound.stop_alarm();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::Sound;
    use crate::config::Config;
    use std::cell::Cell;
    use std::ffi::OsString;
    use std::time::Duration;

    #[derive(Default)]
    struct FakeSound {
        alarm_on: bool,
        started: u32,
        stopped: u32,
    }
    impl Sound for FakeSound {
        fn start_keepalive(&mut self) {}
        fn stop_keepalive(&mut self) {}
        fn start_alarm(&mut self, _: crate::config::AlarmSound) {
            self.alarm_on = true;
            self.started += 1;
        }
        fn stop_alarm(&mut self) {
            self.alarm_on = false;
            self.stopped += 1;
        }
    }

    fn cmd(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    fn run(overlay: &[&str], cfg: &Config, mut asleep_until_call: u32) -> (Dismissed, FakeSound) {
        let clock = Cell::new(0.0f64);
        let mut sound = FakeSound::default();
        let calls = Cell::new(0u32);
        let mut still_asleep = || {
            calls.set(calls.get() + 1);
            if asleep_until_call == 0 {
                true
            } else {
                asleep_until_call -= 1;
                asleep_until_call > 0
            }
        };
        let a = Alarm { overlay_cmd: cmd(overlay), ..Alarm::default() };
        let d = a.run(cfg, &mut sound, &mut still_asleep, &|| clock.get(), &|dt: Duration| {
            clock.set(clock.get() + dt.as_secs_f64());
            std::thread::sleep(Duration::from_millis(20)); // let child processes run
        });
        (d, sound)
    }

    #[test]
    fn stops_when_awake() {
        let (d, s) = run(&["sleep", "100"], &Config::default(), 3);
        assert_eq!(d, Dismissed::Awake);
        assert_eq!((s.started, s.alarm_on), (1, false));
    }

    #[test]
    fn stops_on_overlay_exit_zero() {
        let (d, s) = run(&["true"], &Config::default(), 0);
        assert_eq!(d, Dismissed::Input);
        assert!(!s.alarm_on);
    }

    #[test]
    fn times_out() {
        let cfg = Config { alarm_max_s: 1.0, ..Config::default() };
        let (d, s) = run(&["sleep", "100"], &cfg, 0);
        assert_eq!(d, Dismissed::Timeout);
        assert!(!s.alarm_on);
    }

    #[test]
    fn alarm_keeps_sound_when_overlay_fails() {
        let cfg = Config { alarm_max_s: 1.0, ..Config::default() };
        for overlay in [&["false"][..], &["/nonexistent/overlay"][..]] {
            let (d, s) = run(overlay, &cfg, 0);
            assert_eq!(d, Dismissed::Timeout, "overlay {overlay:?}");
            assert_eq!(s.started, 1);
            assert!(!s.alarm_on);
        }
    }

    #[test]
    fn overlay_failure_is_reported() {
        let cfg = Config { alarm_max_s: 1.0, ..Config::default() };
        let alarm = Alarm { overlay_cmd: ["sh", "-c", "exit 3"].iter().map(OsString::from).collect(), ..Alarm::default() };
        let mut s = FakeSound::default();
        let t = Cell::new(0.0);
        let d = alarm.run(&cfg, &mut s, &mut || true, &|| t.get(), &|dt| {
            std::thread::sleep(Duration::from_millis(100));
            t.set(t.get() + dt.as_secs_f64() + 0.2)
        });
        assert_eq!(d, Dismissed::Timeout);
        assert!(alarm.take_overlay_error().unwrap().contains('3'));
        assert!(alarm.take_overlay_error().is_none());
    }
}
