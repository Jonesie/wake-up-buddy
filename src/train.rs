//! Training: measure how you look awake and asleep, and suggest settings
//! from your own numbers. Only numbers are kept, never images.

use crate::config::Config;
use crate::face::{Analyser, FaceReading};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const POSE_S: u64 = 20;

/// What one pose looked like.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PoseStats {
    pub faces: usize,
    pub frames: usize,
    pub pitch: Option<f32>,
    pub ear: Option<f32>,
    /// Movement inside a 1-second snapshot (share of the eye gap), 90th percentile.
    pub move_p90: Option<f32>,
}

/// Settings worked out from the two poses.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Suggestion {
    pub normal_pitch: f32,
    pub normal_ear: Option<f32>,
    pub slump_head_deg: f32,
    /// None when open and shut eyes read about the same (glasses).
    pub ear_closed_ratio: Option<f32>,
    pub slump_move_max: f32,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TrainResult {
    pub at: String,
    pub awake: PoseStats,
    pub asleep: PoseStats,
    /// Ok: settings to apply. Err: why training didn't work.
    pub suggestion: Result<Suggestion, String>,
}

fn median(mut v: Vec<f32>) -> Option<f32> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(f32::total_cmp);
    Some(v[v.len() / 2])
}

fn p90(mut v: Vec<f32>) -> Option<f32> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(f32::total_cmp);
    Some(v[((v.len() - 1) as f32 * 0.9).round() as usize])
}

/// Summarise one pose from its bursts (each burst is one 1-second snapshot).
pub fn summarize(bursts: &[Vec<Option<FaceReading>>]) -> PoseStats {
    let all: Vec<FaceReading> = bursts.iter().flatten().flatten().copied().collect();
    let moves: Vec<f32> = bursts
        .iter()
        .filter_map(|b| {
            let f: Vec<&FaceReading> = b.iter().flatten().collect();
            if f.len() < 2 {
                return None;
            }
            let eye = f.iter().map(|x| x.eye_dist).sum::<f32>() / f.len() as f32;
            let mut m = 0.0f32;
            for a in &f {
                for c in &f {
                    m = m.max(((a.nose.0 - c.nose.0).powi(2) + (a.nose.1 - c.nose.1).powi(2)).sqrt());
                }
            }
            (eye > 0.0).then(|| m / eye)
        })
        .collect();
    PoseStats {
        faces: all.len(),
        frames: bursts.iter().map(|b| b.len()).sum(),
        pitch: median(all.iter().map(|x| x.pitch_deg).collect()),
        ear: median(all.iter().map(|x| x.ear).collect()),
        move_p90: p90(moves),
    }
}

/// Settings from your awake and asleep poses.
pub fn suggest(awake: &PoseStats, asleep: &PoseStats) -> Result<Suggestion, String> {
    let seen = |p: &PoseStats| p.frames > 0 && p.faces * 2 >= p.frames;
    if !seen(awake) {
        return Err("Couldn't see your face while you sat normally. Check the camera is pointing at you.".into());
    }
    if !seen(asleep) {
        return Err("Couldn't see your face in most of the asleep pose. Try not dropping your head quite so far, or move the camera lower.".into());
    }
    let (Some(up), Some(down)) = (awake.pitch, asleep.pitch) else {
        return Err("Couldn't measure your head angle.".into());
    };
    let drop = up - down;
    if drop < 6.0 {
        return Err(format!("Your head only dropped {drop:.0}° when asleep. Try again and let it fall forward further."));
    }
    let mut notes = vec![];
    // Halfway between awake and asleep.
    let slump_head_deg = (drop / 2.0).round().clamp(3.0, 40.0);
    let ear_closed_ratio = match (awake.ear, asleep.ear) {
        (Some(o), Some(c)) if o > 0.0 && c < 0.85 * o => Some((((o + c) / 2.0) / o * 100.0).round() / 100.0).map(|r| r.clamp(0.4, 0.9)),
        _ => {
            notes.push("Your eyes read about the same open and shut (glasses can do that), so the head-down rule will do the work.".into());
            None
        }
    };
    let still = asleep.move_p90.unwrap_or(0.1);
    let slump_move_max = ((still * 1.5 * 100.0).round() / 100.0).clamp(0.10, 0.40);
    if still > 0.3 {
        notes.push("You moved quite a bit while asleep. Keeping still when you train gives better numbers.".into());
    }
    Ok(Suggestion { normal_pitch: up, normal_ear: awake.ear, slump_head_deg, ear_closed_ratio, slump_move_max, notes })
}

impl Suggestion {
    /// The settings with this training applied.
    pub fn apply(&self, cfg: &Config) -> Config {
        Config {
            trained_pitch: Some(self.normal_pitch),
            trained_ear: self.normal_ear,
            slump_head_deg: self.slump_head_deg,
            ear_closed_ratio: self.ear_closed_ratio.unwrap_or(cfg.ear_closed_ratio),
            slump_move_max: self.slump_move_max,
            ..cfg.clone()
        }
    }
}

pub fn result_path() -> PathBuf {
    crate::metrics::default_dir().join("training.json")
}

pub fn status_path() -> PathBuf {
    crate::metrics::default_dir().join("training-status")
}

pub fn read_result(path: &Path) -> Option<TrainResult> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

const COUNTDOWN: [(u64, &str); 7] = [(5, "15"), (10, "10"), (15, "5"), (16, "4"), (17, "3"), (18, "2"), (19, "1")];
const INTRO: &str = "Wake Up Buddy training. First, sit normally and look at your screen, as you do in a meeting.";
const ASLEEP: &str = "Thanks. Now pretend you've fallen asleep. Let your head drop, close your eyes and keep still. I'll count down.";
const DONE: &str = "Done. You can open your eyes.";

fn status(t: &str) {
    let _ = std::fs::write(status_path(), t);
}

/// Grab 1-second snapshots for `secs`, calling `tick` with the seconds left.
fn measure(dev: &Path, analyser: &mut crate::face::OnnxAnalyser, secs: u64, mut tick: impl FnMut(u64)) -> anyhow::Result<Vec<Vec<Option<FaceReading>>>> {
    let start = Instant::now();
    let mut out = vec![];
    while start.elapsed() < Duration::from_secs(secs) {
        tick(secs.saturating_sub(start.elapsed().as_secs()));
        let frames = crate::camera::grab_burst(dev, 5, Duration::from_secs(1))?;
        out.push(frames.iter().map(|f| analyser.analyse(f)).collect());
    }
    Ok(out)
}

/// The guided session: pauses the watcher, talks you through both poses,
/// counts down out loud while you're "asleep", saves the numbers.
pub fn run(cfg: &Config) -> anyhow::Result<()> {
    crate::sync::request_pause(Duration::from_secs(150));
    let result = session(cfg);
    crate::sync::request_pause(Duration::ZERO);
    let _ = std::fs::remove_file(status_path());
    let r = result?;
    let say = |t: &str| crate::speech::say(&cfg.voice, &cfg.audio_device, t);
    match &r.suggestion {
        Ok(_) => say("Training finished. Open Wake Up Buddy to see the results and apply them."),
        Err(e) => say(&format!("Training didn't work. {e}")),
    }
    Ok(())
}

fn session(cfg: &Config) -> anyhow::Result<TrainResult> {
    let dev = crate::camera::find_camera(&cfg.camera_name)?;
    let mut analyser = crate::face::OnnxAnalyser::new()?;
    status("Getting ready…");
    let (voice, device) = (cfg.voice.clone(), cfg.audio_device.clone());
    let say = |t: &str| crate::speech::say(&voice, &device, t);
    // Natural voices take a moment per phrase: make them all now, so the
    // countdown is on time.
    let words: Vec<&str> = [INTRO, ASLEEP, DONE].into_iter().chain(COUNTDOWN.iter().map(|c| c.1)).collect();
    crate::speech::prepare(&voice, &words);
    say(INTRO);
    std::thread::sleep(Duration::from_secs(2));
    status("Awake: sit normally and look at your screen");
    let awake = measure(&dev, &mut analyser, POSE_S, |left| status(&format!("Awake: sit normally and look at your screen ({left} s)")))?;
    say(ASLEEP);
    std::thread::sleep(Duration::from_secs(3));
    // Count down out loud on a real clock: your eyes are shut.
    let t0 = Instant::now();
    let (v2, d2) = (voice.clone(), device.clone());
    let countdown = std::thread::spawn(move || {
        for (at, word) in COUNTDOWN {
            if let Some(wait) = Duration::from_secs(at).checked_sub(t0.elapsed()) {
                std::thread::sleep(wait);
            }
            crate::speech::say(&v2, &d2, word);
        }
    });
    let asleep = measure(&dev, &mut analyser, POSE_S, |left| status(&format!("Asleep: head down, eyes shut, keep still ({left} s)")))?;
    let _ = countdown.join();
    say(DONE);
    let (awake, asleep) = (summarize(&awake), summarize(&asleep));
    let r = TrainResult {
        at: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
        suggestion: suggest(&awake, &asleep),
        awake,
        asleep,
    };
    let path = result_path();
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(&path, serde_json::to_vec_pretty(&r)?)?;
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(ear: f32, pitch: f32, x: f32) -> Option<FaceReading> {
        Some(FaceReading { ear, pitch_deg: pitch, nose: (x, 0.5), eye_dist: 0.1 })
    }

    fn pose(ear: f32, pitch: f32, wobble: f32) -> PoseStats {
        let bursts: Vec<Vec<Option<FaceReading>>> = (0..20).map(|_| (0..5).map(|i| r(ear, pitch, 0.5 + wobble * i as f32 / 4.0)).collect()).collect();
        summarize(&bursts)
    }

    #[test]
    fn summarises_a_pose() {
        let p = pose(0.28, -10.0, 0.002);
        assert_eq!((p.faces, p.frames), (100, 100));
        assert_eq!((p.pitch, p.ear), (Some(-10.0), Some(0.28)));
        assert!((p.move_p90.unwrap() - 0.02).abs() < 1e-4, "{:?}", p.move_p90);
    }

    #[test]
    fn suggests_settings_halfway_between_awake_and_asleep() {
        let s = suggest(&pose(0.28, -10.0, 0.005), &pose(0.14, -36.0, 0.008)).unwrap();
        assert_eq!(s.normal_pitch, -10.0);
        assert_eq!(s.slump_head_deg, 13.0, "half of the 26° drop");
        assert_eq!(s.ear_closed_ratio, Some(0.75), "halfway between 0.28 and 0.14, as a share of 0.28");
        assert_eq!(s.slump_move_max, 0.12, "1.5 × the asleep wobble of 8%");
        let c = s.apply(&Config::default());
        crate::config::validate(&c).expect("applied settings are valid");
        assert_eq!((c.trained_pitch, c.trained_ear), (Some(-10.0), Some(0.28)));
    }

    #[test]
    fn glasses_keep_the_eye_setting_and_say_why() {
        let s = suggest(&pose(0.24, -10.0, 0.0), &pose(0.23, -30.0, 0.0)).unwrap();
        assert_eq!(s.ear_closed_ratio, None);
        assert_eq!(s.slump_move_max, 0.10, "never stricter than 10%");
        assert!(s.notes[0].contains("glasses"));
        assert_eq!(s.apply(&Config::default()).ear_closed_ratio, Config::default().ear_closed_ratio);
    }

    #[test]
    fn too_small_a_drop_or_no_face_is_an_error() {
        assert!(suggest(&pose(0.28, -10.0, 0.0), &pose(0.14, -13.0, 0.0)).unwrap_err().contains("only dropped 3°"));
        let gone = summarize(&vec![vec![None; 5]; 20]);
        assert!(suggest(&pose(0.28, -10.0, 0.0), &gone).unwrap_err().contains("asleep pose"));
        assert!(suggest(&gone, &pose(0.14, -30.0, 0.0)).unwrap_err().contains("sat normally"));
    }

    #[test]
    fn result_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("training.json");
        let r = TrainResult { at: "2026-12-24 07:00".into(), awake: pose(0.28, -10.0, 0.0), asleep: pose(0.14, -36.0, 0.0), suggestion: Err("nope".into()) };
        std::fs::write(&p, serde_json::to_vec(&r).unwrap()).unwrap();
        assert_eq!(read_result(&p), Some(r));
    }
}
