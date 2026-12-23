//! Settings, loaded from ~/.config/wake-up-buddy/config.toml.

use chrono::NaiveTime;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Which alarm plays (and how the flash looks).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlarmSound {
    /// Gentle: soft paw taps and a light bell, slowly louder.
    CatPaw,
    /// A voice: "Wake up, lazy head!"
    Mother,
    /// A wailing civil-defence siren.
    #[default]
    Nuclear,
}

impl AlarmSound {
    pub const ALL: [AlarmSound; 3] = [AlarmSound::CatPaw, AlarmSound::Mother, AlarmSound::Nuclear];
    pub fn label(self) -> &'static str {
        match self {
            AlarmSound::CatPaw => "Cat's Paw",
            AlarmSound::Mother => "Mother",
            AlarmSound::Nuclear => "Nuclear Fallout Warning",
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            AlarmSound::CatPaw => "cat_paw",
            AlarmSound::Mother => "mother",
            AlarmSound::Nuclear => "nuclear",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub camera_name: String,
    pub burst_frames: usize,
    pub burst_span_s: f32,
    pub interval_s: f32,
    pub followup_s: f32,
    /// Work hours: outside them Wake Up Buddy doesn't watch at all.
    pub work_enabled: bool,
    #[serde(with = "hhmm")]
    pub work_start: NaiveTime,
    #[serde(with = "hhmm")]
    pub work_end: NaiveTime,
    /// "Sleepy time": check more often between these times.
    #[serde(alias = "lunch_enabled")]
    pub sleepy_enabled: bool,
    #[serde(with = "hhmm", alias = "lunch_start")]
    pub sleepy_start: NaiveTime,
    #[serde(with = "hhmm", alias = "lunch_end")]
    pub sleepy_end: NaiveTime,
    #[serde(alias = "lunch_interval_s")]
    pub sleepy_interval_s: f32,
    pub closed_frames_needed: usize,
    /// A frame counts as eyes-closed if EAR < ratio × learned open-eye EAR.
    pub ear_closed_ratio: f32,
    /// Closed threshold used until an open-eye baseline exists.
    pub ear_closed_abs: f32,
    pub head_down_deg: f32,
    /// Max nose movement across a burst, as a fraction of eye distance, to count as "still".
    pub still_max: f32,
    /// Eyes below closed-threshold × this count as shut even if the head moves.
    pub ear_shut_factor: f32,
    /// Head-down needs lids below closed-threshold × this (lowered, not open).
    pub ear_lowered_factor: f32,
    /// Head this far below normal and hardly moving for `slump_checks`
    /// checks in a row, `slump_followup_s` apart.
    pub slump_head_deg: f32,
    pub slump_checks: u32,
    pub slump_followup_s: f32,
    /// Max head movement between checks, as a fraction of eye distance.
    pub slump_move_max: f32,
    pub baseline_window_s: f32,
    pub suspicious_needed: u32,
    pub cooldown_s: f32,
    pub dismiss_awake_s: f32,
    pub alarm_max_s: f32,
    pub keepalive_enabled: bool,
    pub keepalive_amplitude: f32,
    pub snapshots_enabled: bool,
    pub snapshot_dir: PathBuf,
    /// Play a camera click each time the camera takes a look.
    pub shutter_enabled: bool,
    pub alarm_sound: AlarmSound,
    /// Sound output (PipeWire sink name); empty means the system default.
    pub audio_device: String,
    /// Voice for spoken prompts: a Piper voice id, or "" for the robot voice.
    pub voice: String,
    /// Debug: say out loud whenever tracking changes (awake, head down…).
    /// Never saved: switched on from the window, off again at restart.
    #[serde(skip)]
    pub speak_tracking: bool,
    /// An early build saved `speak_tracking`; accept it and drop it.
    #[serde(rename = "speak_tracking", default, skip_serializing)]
    pub old_speak_tracking: bool,
    /// Normal head pitch and eye openness from training: used until enough
    /// is learned live, so a restart doesn't start from nothing.
    pub trained_pitch: Option<f32>,
    pub trained_ear: Option<f32>,
    /// Shown on the flash screen.
    pub alarm_message: String,
}

/// `t` in [start, end); the range may cross midnight.
fn in_range(start: NaiveTime, end: NaiveTime, t: NaiveTime) -> bool {
    if start <= end {
        start <= t && t < end
    } else {
        t >= start || t < end
    }
}

/// Inside "sleepy time".
pub fn in_sleepy_time(c: &Config, t: NaiveTime) -> bool {
    c.sleepy_enabled && in_range(c.sleepy_start, c.sleepy_end, t)
}

/// Inside work hours (always, if work hours are switched off).
pub fn in_work_hours(c: &Config, t: NaiveTime) -> bool {
    !c.work_enabled || in_range(c.work_start, c.work_end, t)
}

/// Checks for settings edited in the window; the message says what to fix.
pub fn validate(c: &Config) -> Result<(), String> {
    if c.work_start == c.work_end {
        return Err("Work hours: start and finish must be different.".into());
    }
    if c.sleepy_start == c.sleepy_end {
        return Err("Sleepy time: start and finish must be different.".into());
    }
    if !(3.0..=40.0).contains(&c.slump_head_deg) {
        return Err("Head down: pick between 3 and 40 degrees.".into());
    }
    if !(2..=10).contains(&c.slump_checks) {
        return Err("Head-down checks: pick between 2 and 10.".into());
    }
    if !(0.3..=0.95).contains(&c.ear_closed_ratio) {
        return Err("Eyes closed below: pick between 30% and 95% of normal.".into());
    }
    if !(0.05..=0.5).contains(&c.slump_move_max) {
        return Err("Stillness limit: pick between 5% and 50%.".into());
    }
    if !(5.0..=600.0).contains(&c.interval_s) {
        return Err("Check every: pick between 5 and 600 seconds.".into());
    }
    if !c.snapshot_dir.is_absolute() {
        return Err("Photo folder must be a full path, like /home/you/Pictures/wake-up-buddy.".into());
    }
    let n = c.alarm_message.trim().chars().count();
    if n == 0 || n > 40 {
        return Err("Message: 1 to 40 characters.".into());
    }
    Ok(())
}

fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("/tmp"))
}

impl Default for Config {
    fn default() -> Self {
        let t = |h| NaiveTime::from_hms_opt(h, 0, 0).expect("valid hour");
        let hm = |h, m| NaiveTime::from_hms_opt(h, m, 0).expect("valid time");
        Self {
            camera_name: "C920".into(),
            burst_frames: 5,
            burst_span_s: 1.0,
            interval_s: 30.0,
            followup_s: 5.0,
            work_enabled: true,
            work_start: hm(8, 0),
            work_end: hm(18, 0),
            sleepy_enabled: true,
            sleepy_start: t(13),
            sleepy_end: t(15),
            sleepy_interval_s: 15.0,
            closed_frames_needed: 4,
            ear_closed_ratio: 0.66,
            ear_closed_abs: 0.175,
            head_down_deg: 25.0,
            still_max: 0.05,
            ear_shut_factor: 0.9,
            ear_lowered_factor: 1.15,
            slump_head_deg: 7.0,
            slump_checks: 3,
            slump_followup_s: 15.0,
            slump_move_max: 0.15,
            baseline_window_s: 1200.0,
            suspicious_needed: 2,
            cooldown_s: 120.0,
            dismiss_awake_s: 3.0,
            alarm_max_s: 60.0,
            keepalive_enabled: true,
            keepalive_amplitude: 0.001,
            snapshots_enabled: false,
            snapshot_dir: home().join("Pictures/wake-up-buddy"),
            shutter_enabled: true,
            alarm_sound: AlarmSound::Nuclear,
            audio_device: String::new(),
            voice: String::new(),
            speak_tracking: false,
            old_speak_tracking: false,
            trained_pitch: None,
            trained_ear: None,
            alarm_message: "WAKE UP!".into(),
        }
    }
}

mod hhmm {
    use chrono::NaiveTime;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(t: &NaiveTime, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&t.format("%H:%M").to_string())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<NaiveTime, D::Error> {
        let s = String::deserialize(d)?;
        NaiveTime::parse_from_str(&s, "%H:%M")
            .or_else(|_| NaiveTime::parse_from_str(&s, "%H:%M:%S"))
            .map_err(serde::de::Error::custom)
    }
}

fn expand_home(p: &Path) -> PathBuf {
    match p.strip_prefix("~") {
        Ok(rest) => home().join(rest),
        Err(_) => p.to_path_buf(),
    }
}

pub fn config_path() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| home().join(".config")).join("wake-up-buddy/config.toml")
}

/// Load settings; a missing file gives the defaults.
pub fn load_config(path: &Path) -> anyhow::Result<Config> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Config::default()),
        Err(e) => return Err(e.into()),
    };
    let mut cfg: Config = toml::from_str(&text)?;
    cfg.snapshot_dir = expand_home(&cfg.snapshot_dir);
    Ok(cfg)
}

/// Save settings, writing only the fields that differ from the defaults.
pub fn save_config(cfg: &Config, path: &Path) -> anyhow::Result<()> {
    let mine = toml::Table::try_from(cfg)?;
    let defaults = toml::Table::try_from(Config::default())?;
    let changed: toml::Table = mine.into_iter().filter(|(k, v)| defaults.get(k) != Some(v)).collect();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, toml::to_string(&changed)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveTime;

    #[test]
    fn work_hours_range() {
        let t = |h, m| NaiveTime::from_hms_opt(h, m, 0).unwrap();
        let c = Config::default();
        assert!(in_work_hours(&c, t(8, 0)) && in_work_hours(&c, t(17, 59)));
        assert!(!in_work_hours(&c, t(7, 59)) && !in_work_hours(&c, t(18, 0)) && !in_work_hours(&c, t(23, 0)));
        assert!(in_work_hours(&Config { work_enabled: false, ..c.clone() }, t(3, 0)));
        let night = Config { work_start: t(22, 0), work_end: t(6, 0), ..c.clone() };
        assert!(in_work_hours(&night, t(2, 0)) && !in_work_hours(&night, t(12, 0)));
        assert!(validate(&Config { work_start: t(9, 0), work_end: t(9, 0), ..c }).is_err());
    }

    #[test]
    fn sleepy_time_range_and_old_names() {
        let t = |h, m| NaiveTime::from_hms_opt(h, m, 0).unwrap();
        let c = Config { sleepy_start: t(13, 0), sleepy_end: t(15, 0), ..Config::default() };
        assert!(in_sleepy_time(&c, t(13, 0)) && in_sleepy_time(&c, t(14, 59)));
        assert!(!in_sleepy_time(&c, t(15, 0)) && !in_sleepy_time(&c, t(12, 59)));
        let night = Config { sleepy_start: t(22, 0), sleepy_end: t(2, 0), ..Config::default() };
        assert!(in_sleepy_time(&night, t(23, 30)) && in_sleepy_time(&night, t(1, 0)));
        assert!(!in_sleepy_time(&night, t(12, 0)));
        assert!(!in_sleepy_time(&Config { sleepy_enabled: false, ..c.clone() }, t(14, 0)));
        let old: Config = toml::from_str("lunch_start = \"12:30\"\nlunch_enabled = false").unwrap();
        assert_eq!((old.sleepy_start, old.sleepy_enabled), (t(12, 30), false));
        assert!(validate(&Config { sleepy_start: t(14, 0), sleepy_end: t(14, 0), ..Config::default() }).is_err());
    }

    #[test]
    fn validate_catches_bad_settings() {
        assert!(validate(&Config::default()).is_ok());
        assert!(validate(&Config { interval_s: 2.0, ..Config::default() }).is_err());
        assert!(validate(&Config { interval_s: 900.0, ..Config::default() }).is_err());
        assert!(validate(&Config { snapshot_dir: "relative/dir".into(), ..Config::default() }).is_err());
        assert!(validate(&Config { alarm_message: "  ".into(), ..Config::default() }).is_err());
        assert!(validate(&Config { alarm_message: "x".repeat(41), ..Config::default() }).is_err());
    }

    #[test]
    fn alarm_sound_and_message_round_trip() {
        let c = Config::default();
        assert_eq!((c.alarm_sound, c.alarm_message.as_str()), (AlarmSound::Nuclear, "WAKE UP!"));
        let t: Config = toml::from_str("alarm_sound = \"cat_paw\"\nalarm_message = \"Oi!\"").unwrap();
        assert_eq!((t.alarm_sound, t.alarm_message.as_str()), (AlarmSound::CatPaw, "Oi!"));
        assert_eq!(AlarmSound::parse("mother"), Some(AlarmSound::Mother));
        assert_eq!(AlarmSound::parse("x"), None);
    }

    #[test]
    fn debug_speech_is_never_saved_or_loaded() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("c.toml");
        save_config(&Config { speak_tracking: true, ..Config::default() }, &p).unwrap();
        assert!(!std::fs::read_to_string(&p).unwrap().contains("speak_tracking"));
        std::fs::write(&p, "speak_tracking = true\n").unwrap();
        assert!(!load_config(&p).unwrap().speak_tracking, "an old saved value is ignored");
    }

    #[test]
    fn trained_normal_saves_and_loads() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("config.toml");
        save_config(&Config::default(), &p).unwrap();
        assert_eq!(load_config(&p).unwrap().trained_pitch, None, "unset stays unset");
        save_config(&Config { trained_pitch: Some(-10.5), trained_ear: Some(0.27), ..Config::default() }, &p).unwrap();
        let c = load_config(&p).unwrap();
        assert_eq!((c.trained_pitch, c.trained_ear), (Some(-10.5), Some(0.27)));
    }

    #[test]
    fn readme_example_config_loads() {
        let readme = include_str!("../README.md");
        let start = readme.find("```toml\n").expect("toml block") + 8;
        let block = &readme[start..start + readme[start..].find("```").unwrap()];
        let c: Config = toml::from_str(block).expect("README example should parse");
        validate(&c).expect("README example should be valid");
        assert_eq!(c.slump_checks, 3);
        assert_eq!(c.audio_device, "");
    }

    #[test]
    fn defaults_match_spec() {
        let c = Config::default();
        assert_eq!(c.camera_name, "C920");
        assert_eq!(c.burst_frames, 5);
        assert_eq!(c.burst_span_s, 1.0);
        assert_eq!(c.interval_s, 30.0);
        assert_eq!(c.followup_s, 5.0);
        assert!(c.sleepy_enabled);
        assert_eq!(c.sleepy_start, NaiveTime::from_hms_opt(13, 0, 0).unwrap());
        assert_eq!(c.sleepy_end, NaiveTime::from_hms_opt(15, 0, 0).unwrap());
        assert_eq!(c.sleepy_interval_s, 15.0);
        assert_eq!(c.closed_frames_needed, 4);
        assert_eq!(c.ear_closed_ratio, 0.66);
        assert_eq!(c.ear_closed_abs, 0.175);
        assert_eq!(c.head_down_deg, 25.0);
        assert_eq!(c.still_max, 0.05);
        assert_eq!(c.baseline_window_s, 1200.0);
        assert_eq!(c.suspicious_needed, 2);
        assert_eq!(c.cooldown_s, 120.0);
        assert_eq!(c.dismiss_awake_s, 3.0);
        assert_eq!(c.alarm_max_s, 60.0);
        assert!(c.keepalive_enabled);
        assert_eq!(c.keepalive_amplitude, 0.001);
        assert!(!c.snapshots_enabled);
        assert_eq!(c.snapshot_dir, dirs::home_dir().unwrap().join("Pictures/wake-up-buddy"));
    }

    #[test]
    fn missing_file_gives_defaults() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(load_config(&d.path().join("nope.toml")).unwrap(), Config::default());
    }

    #[test]
    fn toml_overrides_fields() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("c.toml");
        std::fs::write(&p, "interval_s = 45.0\nsleepy_start = \"12:30\"\nsnapshot_dir = \"~/x\"\n").unwrap();
        let c = load_config(&p).unwrap();
        assert_eq!(c.interval_s, 45.0);
        assert_eq!(c.sleepy_start, NaiveTime::from_hms_opt(12, 30, 0).unwrap());
        assert_eq!(c.snapshot_dir, dirs::home_dir().unwrap().join("x"));
        assert_eq!(c.burst_frames, 5);
    }

    #[test]
    fn unknown_key_errors() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("c.toml");
        std::fs::write(&p, "bogus = 1\n").unwrap();
        assert!(load_config(&p).is_err());
    }

    #[test]
    fn save_then_load_round_trips() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("sub/c.toml");
        let c = Config { interval_s: 20.0, snapshots_enabled: true, sleepy_end: NaiveTime::from_hms_opt(14, 45, 0).unwrap(), ..Config::default() };
        save_config(&c, &p).unwrap();
        assert_eq!(load_config(&p).unwrap(), c);
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(!text.contains("burst_frames"), "only non-default fields are written: {text}");
    }
}
