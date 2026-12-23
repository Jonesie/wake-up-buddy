//! Pure decision logic: is he away, awake, or dozing, and when to ring.

use crate::config::Config;
use crate::face::FaceReading;
use chrono::NaiveDateTime;
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Verdict {
    Away,
    Awake,
    Suspicious,
    /// Head down and still: dozing if it lasts (see `slump_checks`).
    Doubtful,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum Trigger {
    Eyes,
    Head,
    FaceLost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    None,
    Alarm(Trigger),
}

/// His normal head pitch and open-eye EAR, learned from recent awake bursts.
pub struct Baseline {
    window_s: f64,
    samples: VecDeque<(f64, f32, f32)>,
    /// Trained normal (pitch, EAR), used while nothing has been learned live.
    trained: (Option<f32>, Option<f32>),
}

fn median(mut v: Vec<f32>) -> Option<f32> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let n = v.len();
    Some(if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 })
}

impl Baseline {
    pub fn new(window_s: f32) -> Self {
        Self { window_s: window_s as f64, samples: VecDeque::new(), trained: (None, None) }
    }

    pub fn add(&mut self, now: f64, pitch_deg: f32, ear: f32) {
        self.samples.push_back((now, pitch_deg, ear));
        while self.samples.front().is_some_and(|s| s.0 < now - self.window_s) {
            self.samples.pop_front();
        }
    }

    pub fn pitch(&self) -> Option<f32> {
        median(self.samples.iter().map(|s| s.1).collect()).or(self.trained.0)
    }

    pub fn ear(&self) -> Option<f32> {
        median(self.samples.iter().map(|s| s.2).collect()).or(self.trained.1)
    }
}

fn faces(r: &[Option<FaceReading>]) -> Vec<FaceReading> {
    r.iter().flatten().copied().collect()
}

fn closed_threshold(b: &Baseline, cfg: &Config) -> f32 {
    b.ear().map_or(cfg.ear_closed_abs, |e| e * cfg.ear_closed_ratio)
}

fn head_down(f: &[FaceReading], b: &Baseline, cfg: &Config) -> bool {
    match (b.pitch(), median(f.iter().map(|x| x.pitch_deg).collect())) {
        (Some(base), Some(p)) => p < base - cfg.head_down_deg,
        _ => false,
    }
}

fn is_still(f: &[FaceReading], cfg: &Config) -> bool {
    still_within(f, cfg.still_max)
}

/// Nose moved at most `limit` × eye distance across the burst.
fn still_within(f: &[FaceReading], limit: f32) -> bool {
    let eye = f.iter().map(|x| x.eye_dist).sum::<f32>() / f.len().max(1) as f32;
    let mut max = 0.0f32;
    for a in f {
        for b in f {
            max = max.max(((a.nose.0 - b.nose.0).powi(2) + (a.nose.1 - b.nose.1).powi(2)).sqrt());
        }
    }
    eye > 0.0 && max / eye <= limit
}

/// Judge one burst of frames.
pub fn score_burst(r: &[Option<FaceReading>], b: &Baseline, cfg: &Config) -> (Verdict, Option<Trigger>) {
    let f = faces(r);
    if f.len() * 2 < r.len() || f.is_empty() {
        return (Verdict::Away, None);
    }
    let thr = closed_threshold(b, cfg);
    let below = |t: f32| f.iter().filter(|x| x.ear < t).count() >= cfg.closed_frames_needed;
    // Clearly shut eyes count even if the head sways or nods.
    if below(thr * cfg.ear_shut_factor) {
        return (Verdict::Suspicious, Some(Trigger::Eyes));
    }
    // Lowered lids could be reading notes: only suspicious when still.
    if is_still(&f, cfg) {
        if below(thr) {
            return (Verdict::Suspicious, Some(Trigger::Eyes));
        }
        // Head down with eyes open is reading a phone, not dozing.
        if head_down(&f, b, cfg) && below(thr * cfg.ear_lowered_factor) {
            return (Verdict::Suspicious, Some(Trigger::Head));
        }
    }
    (Verdict::Awake, None)
}

fn median_nose(f: &[FaceReading]) -> Option<((f32, f32), f32)> {
    Some(((median(f.iter().map(|x| x.nose.0).collect())?, median(f.iter().map(|x| x.nose.1).collect())?), median(f.iter().map(|x| x.eye_dist).collect())?))
}

/// Head lower than normal and still within the burst. The eyes aren't
/// consulted: glasses make them unreadable, so time and stillness decide.
fn doubtful(f: &[FaceReading], b: &Baseline, cfg: &Config) -> bool {
    let (Some(base), Some(p)) = (b.pitch(), median(f.iter().map(|x| x.pitch_deg).collect())) else {
        return false;
    };
    p < base - cfg.slump_head_deg && still_within(f, cfg.slump_move_max)
}

/// What the last check measured, for the window's live panel.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Live {
    pub faces: usize,
    pub frames: usize,
    /// Head pitch now and his normal, degrees (negative is looking down).
    pub pitch: Option<f32>,
    pub normal: Option<f32>,
    pub normal_samples: usize,
    pub ear: Option<f32>,
    pub ear_closed_below: f32,
    /// Nose movement as a fraction of the eye gap: inside the snapshot, and
    /// since the head went down (or since the last check).
    pub move_in_snapshot: Option<f32>,
    pub move_since_last: Option<f32>,
    pub typing: bool,
    pub slump_count: u32,
    pub verdict: Option<Verdict>,
    /// Filled in by the watcher.
    pub next_check_s: f32,
    pub checked_at: String,
}

/// Keeps state across bursts and decides when to ring.
pub struct Detector {
    cfg: Config,
    baseline: Baseline,
    consecutive: u32,
    last: Verdict,
    last_trigger: Option<Trigger>,
    cooldown_until: f64,
    /// Slump in progress: still checks so far, where the nose was, odd checks since.
    slump: Option<(u32, (f32, f32), u8)>,
    /// Keyboard/mouse used on this machine lately: he's awake.
    input_recent: bool,
    prev_nose: Option<((f32, f32), f32)>,
    live: Live,
}

impl Detector {
    pub fn new(cfg: Config) -> Self {
        let mut baseline = Baseline::new(cfg.baseline_window_s);
        baseline.trained = (cfg.trained_pitch, cfg.trained_ear);
        Self { cfg, baseline, consecutive: 0, last: Verdict::Away, last_trigger: None, cooldown_until: f64::MIN, slump: None, input_recent: false, prev_nose: None, live: Live::default() }
    }

    /// Recent keyboard or mouse use on this machine proves he's awake. No
    /// recent use proves nothing (he may be typing on another computer).
    pub fn note_input(&mut self, recent: bool) {
        self.input_recent = recent;
    }

    pub fn set_config(&mut self, cfg: Config) {
        self.baseline.window_s = cfg.baseline_window_s as f64;
        self.baseline.trained = (cfg.trained_pitch, cfg.trained_ear);
        self.cfg = cfg;
    }

    pub fn live(&self) -> &Live {
        &self.live
    }

    /// Measurements for the live panel, against the baseline before this burst.
    fn measure(&self, r: &[Option<FaceReading>]) -> Live {
        let f = faces(r);
        let nose = median_nose(&f);
        let mut mv = None;
        if let Some((_, eye)) = nose {
            let mut m = 0.0f32;
            for a in &f {
                for b in &f {
                    m = m.max(((a.nose.0 - b.nose.0).powi(2) + (a.nose.1 - b.nose.1).powi(2)).sqrt());
                }
            }
            mv = Some(m / eye.max(1e-6));
        }
        let anchor = self.slump.map(|s| s.1).or(self.prev_nose.map(|p| p.0));
        let since = match (nose, anchor) {
            (Some((n, eye)), Some(a)) => Some(((n.0 - a.0).powi(2) + (n.1 - a.1).powi(2)).sqrt() / eye.max(1e-6)),
            _ => None,
        };
        Live {
            faces: f.len(),
            frames: r.len(),
            pitch: median(f.iter().map(|x| x.pitch_deg).collect()),
            normal: self.baseline.pitch(),
            normal_samples: self.baseline.samples.len(),
            ear: median(f.iter().map(|x| x.ear).collect()),
            ear_closed_below: closed_threshold(&self.baseline, &self.cfg),
            move_in_snapshot: mv,
            move_since_last: since,
            typing: self.input_recent,
            ..Live::default()
        }
    }

    pub fn on_burst(&mut self, now: f64, r: &[Option<FaceReading>]) -> (Verdict, Action) {
        let mut live = self.measure(r);
        let out = self.judge(now, r);
        live.slump_count = self.slump.map_or(0, |s| s.0);
        live.verdict = Some(out.0);
        if std::env::var_os("WUB_DEBUG").is_some() {
            eprintln!("debug: {live:?}");
        }
        self.prev_nose = median_nose(&faces(r));
        self.live = live;
        out
    }

    fn judge(&mut self, now: f64, r: &[Option<FaceReading>]) -> (Verdict, Action) {
        let (mut v, mut t) = score_burst(r, &self.baseline, &self.cfg);
        if self.input_recent && v != Verdict::Away {
            // Typing here: awake, whatever the camera thinks. A good moment to
            // learn what normal looks like, if the camera agrees.
            if v == Verdict::Awake {
                let f = faces(r);
                if let (Some(p), Some(e)) = (median(f.iter().map(|x| x.pitch_deg).collect()), median(f.iter().map(|x| x.ear).collect())) {
                    self.baseline.add(now, p, e);
                }
            }
            self.consecutive = 0;
            self.slump = None;
            self.last = Verdict::Awake;
            self.last_trigger = None;
            return (Verdict::Awake, Action::None);
        }
        // Judge a slump against the baseline before this burst, and never
        // let a slumped burst become part of "normal".
        let slumped = v == Verdict::Awake && doubtful(&faces(r), &self.baseline, &self.cfg);
        if v == Verdict::Awake && !slumped {
            let f = faces(r);
            if let (Some(p), Some(e)) = (median(f.iter().map(|x| x.pitch_deg).collect()), median(f.iter().map(|x| x.ear).collect())) {
                self.baseline.add(now, p, e);
            }
        }
        // Face dropped out of view right after a dozing-looking burst: still dozing.
        if v == Verdict::Away && self.last == Verdict::Suspicious && matches!(self.last_trigger, Some(Trigger::Eyes | Trigger::Head)) {
            v = Verdict::Suspicious;
            t = Some(Trigger::FaceLost);
        }
        let mut action = Action::None;
        let f = faces(r);
        // A slump carries on through closed-eye bursts with the head down too.
        let head_low = |f: &[FaceReading]| match (self.baseline.pitch(), median(f.iter().map(|x| x.pitch_deg).collect())) {
            (Some(base), Some(p)) => p < base - self.cfg.slump_head_deg,
            _ => false,
        };
        let part_of_slump = slumped || (v == Verdict::Suspicious && !f.is_empty() && head_low(&f));
        if slumped {
            v = Verdict::Doubtful;
        }
        if part_of_slump {
            let (nose, eye) = median_nose(&f).expect("faces present");
            let moved = |a: (f32, f32)| ((a.0 - nose.0).powi(2) + (a.1 - nose.1).powi(2)).sqrt() / eye.max(1e-6) > self.cfg.slump_move_max;
            self.slump = match self.slump {
                Some((n, prev, _)) if !moved(prev) => Some((n + 1, prev, 0)),
                _ => Some((1, nose, 0)),
            };
            if let Some((n, _, _)) = self.slump
                && n >= self.cfg.slump_checks && now >= self.cooldown_until {
                    action = Action::Alarm(Trigger::Head);
                    self.slump = None;
                    self.consecutive = 0;
                    self.cooldown_until = now + self.cfg.cooldown_s as f64;
                }
        } else {
            // Ride out one odd check; two in a row ends the slump.
            self.slump = match self.slump {
                Some((start, nose, 0)) if v != Verdict::Away => Some((start, nose, 1)),
                _ => None,
            };
        }
        if v == Verdict::Suspicious && now >= self.cooldown_until {
            self.consecutive += 1;
            if self.consecutive >= self.cfg.suspicious_needed {
                action = Action::Alarm(t.unwrap_or(Trigger::Eyes));
                self.consecutive = 0;
                self.cooldown_until = now + self.cfg.cooldown_s as f64;
            }
        } else if v != Verdict::Doubtful {
            self.consecutive = 0;
        }
        self.last = v;
        self.last_trigger = t;
        (v, action)
    }

    pub fn next_interval(&self, wall: NaiveDateTime) -> f32 {
        let c = &self.cfg;
        if self.slump.is_some() && self.last != Verdict::Suspicious {
            c.slump_followup_s
        } else if matches!(self.last, Verdict::Suspicious | Verdict::Doubtful) {
            c.followup_s
        } else if crate::config::in_sleepy_time(c, wall.time()) {
            c.sleepy_interval_s
        } else {
            c.interval_s
        }
    }

    /// Visibly awake: face present, eyes open in most frames, head not down.
    pub fn is_awake(&self, r: &[Option<FaceReading>]) -> bool {
        let f = faces(r);
        if f.is_empty() || f.len() * 2 < r.len() {
            return false;
        }
        let thr = closed_threshold(&self.baseline, &self.cfg);
        f.iter().filter(|x| x.ear >= thr).count() * 2 > r.len() && !head_down(&f, &self.baseline, &self.cfg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::face::FaceReading;
    use chrono::NaiveDate;

    fn r(ear: f32, pitch: f32, nose: (f32, f32)) -> Option<FaceReading> {
        Some(FaceReading { ear, pitch_deg: pitch, nose, eye_dist: 0.1 })
    }
    fn open() -> Vec<Option<FaceReading>> {
        vec![r(0.30, 0.0, (0.5, 0.5)); 5]
    }
    fn closed() -> Vec<Option<FaceReading>> {
        vec![r(0.19, 0.0, (0.5, 0.5)); 5]
    }
    fn at(h: u32, m: u32) -> chrono::NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, 22).unwrap().and_hms_opt(h, m, 0).unwrap()
    }
    fn cfg() -> Config {
        Config::default()
    }
    fn baseline_with(pitch: f32, ear: f32) -> Baseline {
        let mut b = Baseline::new(1200.0);
        b.add(0.0, pitch, ear);
        b
    }

    #[test]
    fn no_face_is_away() {
        let (v, _) = score_burst(&[None; 5], &Baseline::new(1200.0), &cfg());
        assert_eq!(v, Verdict::Away);
    }

    #[test]
    fn open_eyes_is_awake() {
        assert_eq!(score_burst(&open(), &baseline_with(0.0, 0.30), &cfg()).0, Verdict::Awake);
    }

    #[test]
    fn single_blink_is_awake() {
        let mut b = open();
        b[2] = r(0.10, 0.0, (0.5, 0.5));
        assert_eq!(score_burst(&b, &baseline_with(0.0, 0.30), &cfg()).0, Verdict::Awake);
    }

    #[test]
    fn four_closed_still_frames_is_suspicious() {
        let mut b = closed();
        b[0] = r(0.30, 0.0, (0.5, 0.5));
        assert_eq!(score_burst(&b, &baseline_with(0.0, 0.30), &cfg()), (Verdict::Suspicious, Some(Trigger::Eyes)));
    }

    #[test]
    fn head_down_still_is_suspicious() {
        // head dropped, lids lowered (0.21 < 0.198 * 1.15), still
        let b = vec![r(0.21, -30.0, (0.5, 0.5)); 5];
        assert_eq!(score_burst(&b, &baseline_with(0.0, 0.30), &cfg()), (Verdict::Suspicious, Some(Trigger::Head)));
    }

    fn slumped(ear: f32, nose_x: f32) -> Vec<Option<FaceReading>> {
        vec![r(ear, -28.0, (nose_x, 0.5)); 5]
    }

    fn desk_detector() -> Detector {
        // normal at the desk: eyes 0.266, head -5 deg (cut-off 0.176, unclear up to 0.202)
        let mut d = Detector::new(cfg());
        d.baseline = baseline_with(-5.0, 0.266);
        d
    }

    #[test]
    fn slumped_and_still_rings_on_the_third_check_in_a_row() {
        let mut d = desk_detector();
        let (v, a) = d.on_burst(0.0, &slumped(0.185, 0.5));
        assert_eq!((v, a), (Verdict::Doubtful, Action::None), "first: maybe asleep");
        assert_eq!(d.next_interval(at_(10, 0)), cfg().slump_followup_s, "look again soon");
        let (_, a) = d.on_burst(15.0, &slumped(0.185, 0.5));
        assert_eq!(a, Action::None, "second: still not sure");
        let (_, a) = d.on_burst(30.0, &slumped(0.185, 0.5));
        assert_eq!(a, Action::Alarm(Trigger::Head), "third in a row: ring");
    }

    #[test]
    fn live_panel_shows_what_the_last_check_saw() {
        let mut d = desk_detector();
        d.on_burst(0.0, &slumped(0.185, 0.5));
        let l = d.live().clone();
        assert_eq!((l.faces, l.frames), (5, 5));
        assert_eq!(l.pitch, Some(-28.0));
        assert_eq!(l.normal, Some(-5.0), "normal from before this check");
        assert_eq!(l.normal_samples, 1);
        assert_eq!(l.move_in_snapshot, Some(0.0));
        assert_eq!(l.move_since_last, None, "nothing to compare with yet");
        assert_eq!((l.slump_count, l.verdict, l.typing), (1, Some(Verdict::Doubtful), false));
        d.on_burst(15.0, &slumped(0.185, 0.505));
        let l = d.live();
        assert!((l.move_since_last.unwrap() - 0.05).abs() < 1e-3, "{:?}", l.move_since_last);
        assert_eq!(l.slump_count, 2);
    }

    #[test]
    fn trained_normal_works_straight_after_a_restart() {
        let mut d = Detector::new(Config { trained_pitch: Some(-5.0), trained_ear: Some(0.266), ..cfg() });
        assert_eq!(d.on_burst(0.0, &slumped(0.185, 0.5)).0, Verdict::Doubtful, "no live learning needed");
        let mut fresh = Detector::new(cfg());
        assert_eq!(fresh.on_burst(0.0, &slumped(0.185, 0.5)).0, Verdict::Awake, "untrained: no normal yet");
    }

    #[test]
    fn slump_check_count_is_a_setting() {
        let mut d = Detector::new(Config { slump_checks: 2, ..cfg() });
        d.baseline = baseline_with(-5.0, 0.266);
        assert_eq!(d.on_burst(0.0, &slumped(0.185, 0.5)).1, Action::None);
        assert_eq!(d.on_burst(15.0, &slumped(0.185, 0.5)).1, Action::Alarm(Trigger::Head));
    }

    fn at_(h: u32, m: u32) -> chrono::NaiveDateTime {
        at(h, m)
    }

    #[test]
    fn recent_linux_input_means_awake() {
        let mut d = desk_detector();
        d.note_input(true);
        for i in 0..20 {
            let (v, a) = d.on_burst(i as f64 * 5.0, &slumped(0.15, 0.5));
            assert_eq!((v, a), (Verdict::Awake, Action::None), "check {i}");
        }
        // typing stops: the camera decides again
        d.note_input(false);
        let (v, _) = d.on_burst(200.0, &slumped(0.15, 0.5));
        assert_eq!(v, Verdict::Suspicious);
    }

    #[test]
    fn learns_normal_while_typing() {
        // 14:14 desk test: always typing on Linux, so "normal" was never learned
        let mut d = Detector::new(cfg());
        d.note_input(true);
        for i in 0..4 {
            d.on_burst(i as f64 * 15.0, &[r(0.30, -6.0, (0.5, 0.5)); 5]);
        }
        assert_eq!(d.baseline.pitch(), Some(-6.0));
        d.note_input(false);
        let mut rang = false;
        for i in 4..8 {
            rang |= d.on_burst(i as f64 * 15.0, &[r(0.22, -30.0, (0.5, 0.5)); 5]).1 == Action::Alarm(Trigger::Head);
        }
        assert!(rang);
    }

    #[test]
    fn small_jitter_inside_a_snapshot_still_counts_as_slumped() {
        // head down at 14:15: 0.066 of the eye distance inside one second
        let mut d = Detector::new(cfg());
        d.baseline = baseline_with(-6.0, 0.30);
        let jitter = |i: usize| (0..5).map(|k| r(0.22, -30.0, (0.5 + if k == i % 5 { 0.0066 } else { 0.0 }, 0.5))).collect::<Vec<_>>();
        let mut rang = false;
        for i in 0..3 {
            rang |= d.on_burst(i as f64 * 15.0, &jitter(i)).1 == Action::Alarm(Trigger::Head);
        }
        assert!(rang);
    }

    #[test]
    fn one_odd_check_does_not_restart_the_slump() {
        let mut d = desk_detector();
        let mut alarmed = false;
        for i in 0..14 {
            let ear = if i == 6 { 0.245 } else { 0.185 }; // one check reads open
            let (_, a) = d.on_burst(i as f64 * 5.0, &slumped(ear, 0.5));
            alarmed |= a == Action::Alarm(Trigger::Head);
        }
        assert!(alarmed, "a single odd reading shouldn't reset the minute");
    }

    #[test]
    fn glasses_doze_from_the_desk_log() {
        // 11:30-11:32 log, normal about 0.27 at -11 deg
        let mut d = Detector::new(cfg());
        d.baseline = baseline_with(-11.0, 0.27);
        let mut alarmed = false;
        for (i, (e, p)) in [(0.181, -23.6), (0.173, -25.3), (0.187, -34.2), (0.181, -24.0), (0.185, -24.5), (0.180, -25.0), (0.183, -24.2), (0.186, -23.9), (0.182, -24.8), (0.184, -25.1), (0.181, -24.4), (0.183, -24.0), (0.182, -24.6), (0.185, -24.3)].iter().enumerate() {
            let (_, a) = d.on_burst(i as f64 * 5.0, &[r(*e, *p, (0.5, 0.5)); 5]);
            alarmed |= a != Action::None;
        }
        assert!(alarmed);
    }

    #[test]
    fn moving_between_checks_resets_the_slump_clock() {
        let mut d = desk_detector();
        for i in 0..30 {
            // head shifts by 30% of the eye distance between checks (reading, scrolling)
            let x = if i % 2 == 0 { 0.5 } else { 0.53 };
            let (_, a) = d.on_burst(i as f64 * 5.0, &slumped(0.185, x));
            assert_eq!(a, Action::None, "check {i}");
        }
    }

    #[test]
    fn head_down_and_still_rings_whatever_the_eyes_say() {
        // glasses at 13:58: eyes read open (0.23), head about 8 deg below normal
        let mut d = Detector::new(cfg());
        d.baseline = baseline_with(-15.0, 0.27);
        let mut rang = false;
        for i in 0..3 {
            let (_, a) = d.on_burst(i as f64 * 15.0, &[r(0.23, -23.0, (0.5, 0.5)); 5]);
            rang |= a == Action::Alarm(Trigger::Head);
        }
        assert!(rang);
    }

    #[test]
    fn head_at_normal_angle_never_slumps() {
        let mut d = Detector::new(cfg());
        d.baseline = baseline_with(-15.0, 0.27);
        for i in 0..10 {
            let (v, a) = d.on_burst(i as f64 * 15.0, &[r(0.23, -19.0, (0.5, 0.5)); 5]);
            assert_eq!((v, a), (Verdict::Awake, Action::None), "check {i}");
        }
    }

    #[test]
    fn head_down_still_with_eyes_open_is_awake() {
        // reading a phone held still: head down, eyes open
        let b = vec![r(0.30, -30.0, (0.5, 0.5)); 5];
        assert_eq!(score_burst(&b, &baseline_with(0.0, 0.30), &cfg()), (Verdict::Awake, None));
    }

    #[test]
    fn clearly_shut_eyes_count_even_when_head_sways() {
        // 0.16 < 0.198 * 0.9: shut, whatever the head does
        let b: Vec<_> = (0..5).map(|i| r(0.16, -30.0, (0.5 + 0.02 * i as f32, 0.5))).collect();
        assert_eq!(score_burst(&b, &baseline_with(0.0, 0.30), &cfg()), (Verdict::Suspicious, Some(Trigger::Eyes)));
    }

    #[test]
    fn stillness_boundary_for_lowered_lids() {
        let base = baseline_with(0.0, 0.30);
        // eye_dist 0.1, still_max 0.05 -> limit 0.005 of nose travel
        let under: Vec<_> = (0..5).map(|i| r(0.19, 0.0, (0.5 + 0.001 * i as f32, 0.5))).collect();
        let over: Vec<_> = (0..5).map(|i| r(0.19, 0.0, (0.5 + 0.0015 * i as f32, 0.5))).collect();
        assert_eq!(score_burst(&under, &base, &cfg()).0, Verdict::Suspicious);
        assert_eq!(score_burst(&over, &base, &cfg()).0, Verdict::Awake);
    }

    #[test]
    fn moving_head_down_is_not_suspicious() {
        // looking down at notes: head down, lids lowered, but moving
        let b: Vec<_> = (0..5).map(|i| r(0.19, -30.0, (0.5 + 0.02 * i as f32, 0.5))).collect();
        assert_eq!(score_burst(&b, &baseline_with(0.0, 0.30), &cfg()).0, Verdict::Awake);
    }

    #[test]
    fn closed_threshold_uses_baseline_ear_when_present() {
        let b = baseline_with(0.0, 0.30); // threshold 0.198
        assert_eq!(score_burst(&[r(0.19, 0.0, (0.5, 0.5)); 5], &b, &cfg()).0, Verdict::Suspicious);
        assert_eq!(score_burst(&[r(0.21, 0.0, (0.5, 0.5)); 5], &b, &cfg()).0, Verdict::Awake);
        // no baseline: absolute 0.175
        let none = Baseline::new(1200.0);
        assert_eq!(score_burst(&[r(0.17, 0.0, (0.5, 0.5)); 5], &none, &cfg()).0, Verdict::Suspicious);
        assert_eq!(score_burst(&[r(0.18, 0.0, (0.5, 0.5)); 5], &none, &cfg()).0, Verdict::Awake);
    }

    #[test]
    fn measured_desk_values_2026_12_22() {
        // guided check: normal 0.266 at -5 deg; closed 0.153-0.170; phone 0.182-0.242 at -23 deg, still
        let b = baseline_with(-5.0, 0.266);
        let phone = [0.199, 0.184, 0.223, 0.190, 0.205].map(|e| r(e, -23.9, (0.5, 0.5)));
        assert_eq!(score_burst(&phone, &b, &cfg()).0, Verdict::Awake);
        let closed = [0.159, 0.153, 0.170, 0.160, 0.155].map(|e| r(e, -5.8, (0.5, 0.5)));
        assert_eq!(score_burst(&closed, &b, &cfg()), (Verdict::Suspicious, Some(Trigger::Eyes)));
        // and with no baseline yet
        let none = Baseline::new(1200.0);
        assert_eq!(score_burst(&phone, &none, &cfg()).0, Verdict::Awake);
        assert_eq!(score_burst(&closed, &none, &cfg()).0, Verdict::Suspicious);
    }

    #[test]
    fn two_suspicious_in_a_row_alarms() {
        let mut d = Detector::new(cfg());
        d.on_burst(0.0, &open());
        assert_eq!(d.on_burst(30.0, &closed()), (Verdict::Suspicious, Action::None));
        assert_eq!(d.on_burst(35.0, &closed()), (Verdict::Suspicious, Action::Alarm(Trigger::Eyes)));
    }

    #[test]
    fn suspicious_then_awake_resets() {
        let mut d = Detector::new(cfg());
        d.on_burst(0.0, &open());
        d.on_burst(30.0, &closed());
        d.on_burst(35.0, &open());
        assert_eq!(d.on_burst(65.0, &closed()).1, Action::None);
    }

    #[test]
    fn face_lost_after_suspicious_counts_as_suspicious() {
        let mut d = Detector::new(cfg());
        d.on_burst(0.0, &open());
        d.on_burst(30.0, &closed());
        assert_eq!(d.on_burst(35.0, &[None; 5]), (Verdict::Suspicious, Action::Alarm(Trigger::FaceLost)));
    }

    #[test]
    fn away_without_prior_suspicious_is_away() {
        let mut d = Detector::new(cfg());
        d.on_burst(0.0, &open());
        assert_eq!(d.on_burst(30.0, &[None; 5]), (Verdict::Away, Action::None));
        assert_eq!(d.on_burst(60.0, &[None; 5]), (Verdict::Away, Action::None));
    }

    #[test]
    fn cooldown_blocks_second_alarm() {
        let mut d = Detector::new(cfg());
        d.on_burst(-60.0, &open());
        d.on_burst(-5.0, &closed());
        assert_eq!(d.on_burst(0.0, &closed()).1, Action::Alarm(Trigger::Eyes));
        d.on_burst(30.0, &closed());
        assert_eq!(d.on_burst(35.0, &closed()).1, Action::None);
        d.on_burst(130.0, &closed());
        assert_eq!(d.on_burst(135.0, &closed()).1, Action::Alarm(Trigger::Eyes));
    }

    #[test]
    fn baseline_drops_samples_older_than_window() {
        let mut b = Baseline::new(1200.0);
        b.add(0.0, -10.0, 0.30);
        b.add(1300.0, 5.0, 0.28);
        assert_eq!(b.pitch(), Some(5.0));
        assert_eq!(b.ear(), Some(0.28));
        assert_eq!(Baseline::new(1200.0).pitch(), None);
    }

    #[test]
    fn interval_normal_followup_lunch_and_disabled() {
        let mut d = Detector::new(cfg());
        assert_eq!(d.next_interval(at(10, 0)), 30.0);
        assert_eq!(d.next_interval(at(13, 30)), 15.0);
        assert_eq!(d.next_interval(at(15, 0)), 30.0);
        d.on_burst(0.0, &open());
        d.on_burst(30.0, &closed());
        assert_eq!(d.next_interval(at(10, 0)), 5.0);
        let mut off = Detector::new(Config { sleepy_enabled: false, ..cfg() });
        off.on_burst(0.0, &open());
        assert_eq!(off.next_interval(at(13, 30)), 30.0);
    }

    #[test]
    fn is_awake_cases() {
        let mut d = Detector::new(cfg());
        d.on_burst(0.0, &open());
        assert!(d.is_awake(&open()));
        assert!(!d.is_awake(&closed()));
        assert!(!d.is_awake(&[None; 5]));
        assert!(!d.is_awake(&[r(0.30, -30.0, (0.5, 0.5)); 5]));
    }
}
