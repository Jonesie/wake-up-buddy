# Wake Up Buddy Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A single Rust binary for the user's Linux desktop that watches him through the C920 webcam while he works on his work laptop, flashes the screen + sounds an alarm when he dozes off, records metrics, and shows them on a local dashboard.

**Architecture:** A watcher thread grabs short camera bursts, turns each frame into a `FaceReading` (ONNX face detector + face-landmark model), and feeds a pure, fully unit-tested `Detector` state machine that decides Away / Awake / Suspicious and when to alarm. Side effects (idle inhibit, soundbar keep-alive, alarm, metrics, photo) sit behind traits so the watcher loop is tested with fakes. The alarm overlay runs as a subcommand of the same binary (`wake-up-buddy overlay`) so GTK never shares a process with the tray and the async dashboard server.

**Tech Stack:** Rust (stable, 2021 edition). Crates: `v4l` (capture), `zune-jpeg` (MJPEG decode), `image` (resize, JPEG encode for photos), `ort` 2.x with static linking (`download-binaries`) + `ndarray` (inference), `csv`, `serde` + `toml`, `chrono`, `zbus` (idle inhibit), `ksni` (tray), `rodio` (alarm sound + keep-alive), `axum` + `tokio` (dashboard), `gtk4` + `gtk4-layer-shell` (overlay), `clap`, `dirs`, `anyhow`/`thiserror`. Dev: `tempfile`, `reqwest` (blocking, dashboard tests).

**Spec:** `docs/superpowers/specs/2026-12-22-wake-up-buddy-design.md`

## Global Constraints

- One binary, `wake-up-buddy`. Model files embedded with `include_bytes!`; dashboard HTML embedded with `include_str!`. Allowed runtime deps: system shared libs only (GTK4, gtk4-layer-shell, ALSA/PipeWire, D-Bus).
- Runs only on the Linux machine (COSMIC, Wayland). Nothing on the work laptop.
- No image is ever sent anywhere. The only image ever written to disk is the optional one-per-alarm photo (off by default): the most-asleep frame (lowest eye openness) of the triggering burst, JPEG named `YYYY-MM-DD_HHMMSS.jpg`, in the configured folder (default `~/Pictures/wake-up-buddy`). All other frames live only in memory.
- Camera chosen by name (`C920`), never by fixed `/dev/videoN`. Opened for each burst, released between bursts.
- Linux keyboard/mouse activity and lock state are never triggers.
- Burst: 5 frames over ~1 s. Interval 30 s; follow-up after a suspicious burst 5 s; 13:00–15:00 interval 15 s (configurable, can be disabled).
- Burst "eyes closed" = closed in ≥ 4 of 5 frames. "Head down" = pitch ≥ 25° below baseline.
- Baseline = rolling median of awake bursts over the last 20 minutes.
- Alarm after 2 suspicious bursts in a row. Cooldown 120 s after an alarm.
- Dismissal: awake on camera for ~3 s, OR click/key on the overlay, OR 60 s max.
- Alarm sound: ~2 s soft rising lead-in, then loud repeating buzzer.
- Keep-alive: near-silent pink noise, amplitude 0.001, while a face is present; stopped when away. On by default.
- Idle inhibit held while a face is present, released when away.
- Metrics: plain CSV files with header rows in `~/.local/state/wake-up-buddy/`: `checks-YYYY-MM.csv` (one file per month), `alarms.csv`, `events.csv`. Append-only. Config: `~/.config/wake-up-buddy/config.toml`.
- Dashboard binds `127.0.0.1` only; no external scripts, fonts or CDNs.
- Downloading model files, taking camera frames of the user, installing system packages, and changing his lock settings each need his explicit OK in chat first.

## Review Focus

1. **Looking down at notes/phone** (head down, lids lowered, but moving) → no alarm. Test in Task 2 (`moving_head_down_is_not_suspicious`).
2. **Head drops so far the face is lost** right after a suspicious burst → counts as suspicious, so the alarm still fires. Test in Task 2 (`face_lost_after_suspicious_counts_as_suspicious`).
3. **Camera busy or unplugged** → `camera_error` event, retry next interval, no panic, no alarm, inhibit released. Test in Task 6 (`camera_error_is_recorded_and_loop_continues`).
4. **Overlay can't show** (screen locked, layer-shell missing) → sound still plays, app keeps running. Test in Task 4 (`alarm_keeps_sound_when_overlay_fails`).
5. **Photo folder missing or not writable** → created if missing; if still unwritable, `snapshot_error` event and the alarm rings anyway. Test in Task 6 (`unwritable_snapshot_dir_still_alarms`).

---

## File Structure

```
wake-up-buddy/
  Cargo.toml
  models/                 # ONNX files, committed (small, permissively licensed)
  src/
    main.rs        # clap: `run` (default), `overlay`, `angle-check`, `test-alarm`
    config.rs      # Config + load/save
    detector.rs    # pure decision logic: Baseline, score_burst, Detector
    face.rs        # FaceReading, landmark maths, OnnxAnalyser
    camera.rs      # find camera by name, grab a burst
    alarm.rs       # sound synthesis, Alarm orchestration
    overlay.rs     # GTK4 layer-shell flashing window (overlay subcommand)
    audio.rs       # rodio output: keep-alive noise + alarm playback
    inhibit.rs     # idle inhibit over D-Bus
    metrics.rs     # CSV metrics store + dashboard queries
    snapshot.rs    # save the one-per-alarm photo
    watcher.rs     # loop wiring, traits, pause state
    dashboard.rs   # axum server on 127.0.0.1
    dashboard.html # single page, inline SVG chart, no external assets
    tray.rs        # ksni tray
  systemd/wake-up-buddy.service
```

---

### Task 0: Face pipeline + camera-angle check (gate)

Proves the riskiest part (ONNX face landmarks in Rust) and that the C920 sees the user while he faces the work laptop. If either fails, stop and report.

**Files:** Create `Cargo.toml`, `src/main.rs`, `src/camera.rs`, `src/face.rs`, `models/`, `models/LICENSES.md`. `git init`, `.gitignore` (`target/`), commit existing `docs/` first on its own.

**Models (starting choice; builder may swap for an equivalent with a permissive licence, ≤ 5 MB each, that gives eye-contour landmarks):**
- Face detector: OpenCV Zoo YuNet `face_detection_yunet_2023mar.onnx` (MIT).
- Landmarks: MediaPipe Face Mesh `face_landmark` (468 points with z; Apache-2.0), converted to ONNX once (e.g. `tflite2onnx` in a throwaway venv in the scratchpad) and committed. Record source URLs and licences in `models/LICENSES.md`.

**Interfaces — Produces:**
```rust
pub fn find_camera(name: &str) -> Result<PathBuf, CameraError>   // scan /sys/class/video4linux/*/name, first capture-capable match
pub struct Frame { pub rgb: image::RgbImage }
pub fn grab_burst(dev: &Path, frames: usize, span: Duration) -> Result<Vec<Frame>, CameraError> // opens, MJPEG 640x480, decodes, drops on return
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FaceReading { pub ear: f32, pub pitch_deg: f32, pub nose: (f32, f32), pub eye_dist: f32 }
pub trait Analyser { fn analyse(&mut self, f: &Frame) -> Option<FaceReading>; }
pub struct OnnxAnalyser { /* ort sessions */ }  // new() loads include_bytes! models
```
- `ear` = mean eye aspect ratio of both eyes (MediaPipe indices left 33,160,158,133,153,144; right 362,385,387,263,373,380): `(|p2-p6| + |p3-p5|) / (2|p1-p4|)`.
- `pitch_deg` from 3D landmarks: face "up" vector = point 10 → 152 reversed, "across" = 33 → 263; normal = across × up; pitch = `atan2(-normal.y, -normal.z)` in degrees; head-down negative.
- `nose` = landmark 1 (normalised image coords); `eye_dist` = |33 − 263| (normalised).

- [ ] **Step 1:** `git init`; commit `docs/` alone. `cargo init --name wake-up-buddy`; add crates for this task.
- [ ] **Step 2: Ask the user** to OK downloading the two model sources (name, URL, size). Wait for yes. Convert, commit to `models/` with `LICENSES.md`.
- [ ] **Step 3: Unit tests** in `face.rs`: `ear_open_eye_fixture` (hand-made 6 points, open → ≈ 0.30 ± 0.01), `ear_closed_eye_fixture` (≈ 0.05), `pitch_of_frontal_face_is_zero` (synthetic landmarks → |pitch| < 1°), `pitch_of_face_rotated_down_30` (rotate the synthetic points −30° about X → −30 ± 1°), `analyse_blank_frame_is_none`. In `camera.rs`: `find_camera_missing_name_errors`, `grab_burst_bad_device_errors`.
- [ ] **Step 4:** Run `cargo test`, expect FAIL. Implement. Run, expect PASS.
- [ ] **Step 5:** `angle-check` subcommand: 20 s at ~5 fps, prints per frame `face? ear pitch`, then `% frames with face`, mean ear first/second half. Never saves frames.
- [ ] **Step 6: Ask the user** to OK running it; he faces the work laptop 10 s eyes open, then 10 s eyes closed. `cargo run --release -- angle-check`.
  Pass: face in ≥ 90 % of frames; mean `ear` clearly lower in the closed half. Record the numbers in the spec under "Left to the builder", and set the starting `ear_closed_abs` from them.
- [ ] **Step 7:** Commit.

---

### Task 1: Config

**Files:** Create `src/config.rs`

**Interfaces — Produces:**
```rust
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub camera_name: String,          // "C920"
    pub burst_frames: usize,          // 5
    pub burst_span_s: f32,            // 1.0
    pub interval_s: f32,              // 30.0
    pub followup_s: f32,              // 5.0
    pub lunch_enabled: bool,          // true
    pub lunch_start: NaiveTime,       // 13:00   (TOML "13:00")
    pub lunch_end: NaiveTime,         // 15:00
    pub lunch_interval_s: f32,        // 15.0
    pub closed_frames_needed: usize,  // 4
    pub ear_closed_ratio: f32,        // 0.75 closed if ear < ratio × baseline open ear (Task 0 numbers)
    pub ear_closed_abs: f32,          // 0.235 used until a baseline exists (Task 0 numbers)
    pub head_down_deg: f32,           // 25.0
    pub still_max: f32,               // 0.05 nose movement / eye_dist across burst
    pub baseline_window_s: f32,       // 1200.0
    pub suspicious_needed: u32,       // 2
    pub cooldown_s: f32,              // 120.0
    pub dismiss_awake_s: f32,         // 3.0
    pub alarm_max_s: f32,             // 60.0
    pub keepalive_enabled: bool,      // true
    pub keepalive_amplitude: f32,     // 0.001
    pub snapshots_enabled: bool,      // false
    pub snapshot_dir: PathBuf,        // ~/Pictures/wake-up-buddy (expand ~ on load)
    pub dashboard_port: u16,          // 8765
}
pub fn config_path() -> PathBuf
pub fn load_config(path: &Path) -> anyhow::Result<Config>   // missing file → Default
pub fn save_config(cfg: &Config, path: &Path) -> anyhow::Result<()>
```

- [ ] **Step 1: Tests:** `defaults_match_spec` (every value above), `missing_file_gives_defaults`, `toml_overrides_fields` (`interval_s = 45.0`, `lunch_start = "12:30"`, `snapshot_dir = "~/x"` → home-expanded), `unknown_key_errors`, `save_then_load_round_trips`.
- [ ] **Step 2:** FAIL. **Step 3:** Implement. **Step 4:** PASS. **Step 5:** Commit.

---

### Task 2: Detector (pure logic)

No camera, no clock calls: `now` (seconds, monotonic) and `wall` (`NaiveDateTime`) are passed in.

**Files:** Create `src/detector.rs`

**Interfaces:**
- Consumes: `FaceReading`, `Config`.
- Produces:
```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum Verdict { Away, Awake, Suspicious }
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum Trigger { Eyes, Head, FaceLost }
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum Action { None, Alarm(Trigger) }
pub struct Baseline { /* (t, pitch, ear) samples */ }
impl Baseline {
    pub fn new(window_s: f32) -> Self;
    pub fn add(&mut self, now: f64, pitch_deg: f32, ear: f32);
    pub fn pitch(&self) -> Option<f32>;   // median within window
    pub fn ear(&self) -> Option<f32>;
}
pub fn score_burst(r: &[Option<FaceReading>], b: &Baseline, cfg: &Config) -> (Verdict, Option<Trigger>);
pub struct Detector { /* cfg, baseline, consecutive, last verdict, cooldown_until */ }
impl Detector {
    pub fn new(cfg: Config) -> Self;
    pub fn set_config(&mut self, cfg: Config);
    pub fn on_burst(&mut self, now: f64, r: &[Option<FaceReading>]) -> (Verdict, Action);
    pub fn next_interval(&self, wall: NaiveDateTime) -> f32;
    pub fn is_awake(&self, r: &[Option<FaceReading>]) -> bool;
}
```

Rules (from the spec):
- `score_burst`: faces in fewer than half the frames → Away. Closed threshold = `ear_closed_ratio × baseline.ear()` if a baseline exists, else `ear_closed_abs`; a frame is closed if `ear <` threshold. Head down if baseline pitch exists and `pitch < base − head_down_deg`. Still if max nose displacement across face frames / mean `eye_dist` ≤ `still_max`. Suspicious = still AND (≥ `closed_frames_needed` closed → `Eyes`; else head down → `Head`). Otherwise Awake.
- `on_burst`: Awake bursts add their median pitch/ear to the baseline. Away right after Suspicious → Suspicious with `FaceLost`. Count consecutive Suspicious; at `suspicious_needed` → `Alarm(trigger of the latest)`, reset count, cooldown until `now + cooldown_s`; no Alarm during cooldown.
- `next_interval`: `followup_s` after Suspicious; else `lunch_interval_s` if enabled and `lunch_start ≤ wall.time() < lunch_end`; else `interval_s`.
- `is_awake`: face in most frames, most frames not closed, not head down.

- [ ] **Step 1: Tests** (helper `r(ear, pitch, nose)` with `eye_dist = 0.1`):
  `no_face_is_away`, `open_eyes_is_awake`, `single_blink_is_awake`, `four_closed_still_frames_is_suspicious`, `head_down_still_is_suspicious` (baseline pitch 0, burst −30, eyes open), `moving_head_down_is_not_suspicious` (pitch −30, closed, nose moves 0.02/frame → Awake) — Review Focus 1, `two_suspicious_in_a_row_alarms`, `suspicious_then_awake_resets`, `face_lost_after_suspicious_counts_as_suspicious` (→ `Alarm(FaceLost)`) — Review Focus 2, `away_without_prior_suspicious_is_away`, `cooldown_blocks_second_alarm` (alarm at 0; suspicious at 30,35 → None; at 130,135 → Alarm), `baseline_drops_samples_older_than_window`, `closed_threshold_uses_baseline_ear_when_present` (baseline ear 0.30 → frame with ear 0.20 is closed, 0.24 is not), `interval_normal_followup_lunch_and_disabled` (10:00 → 30, after Suspicious → 5, 13:30 → 15, lunch off → 30), `is_awake_cases`.
- [ ] **Step 2:** FAIL. **Step 3:** Implement. **Step 4:** PASS. **Step 5:** Commit.

---

### Task 3: Audio (alarm sound + keep-alive)

**Files:** Create `src/audio.rs`

**Interfaces — Produces:**
```rust
pub fn alarm_samples(rate: u32, lead_in_s: f32, buzz_s: f32) -> Vec<f32>
    // lead-in: 440 Hz sine, amplitude ramps 0 → 0.3; then square wave alternating 880/660 Hz every 0.25 s at 0.9
pub fn pink_noise(rate: u32, amplitude: f32) -> impl rodio::Source<Item = f32> + Send   // infinite (Paul Kellet filter)
pub trait Sound { fn start_keepalive(&mut self); fn stop_keepalive(&mut self); fn start_alarm(&mut self); fn stop_alarm(&mut self); }
pub struct RodioSound { /* OutputStream, keepalive Sink, alarm Sink */ }   // all methods idempotent; alarm loops
```

- [ ] **Step 1: Tests:** `alarm_has_quiet_lead_in_then_loud` (rate 48000: peak of first 2 s ≤ 0.31; peak after ≥ 0.89), `pink_noise_peak_within_amplitude` (first 48 000 samples, peak ≤ 0.001 × 4 and RMS > 0).
- [ ] **Step 2:** FAIL. **Step 3:** Implement. **Step 4:** PASS.
- [ ] **Step 5: Manual:** `cargo run -- test-alarm --sound-only` plays the lead-in + buzzer on the soundbar.
- [ ] **Step 6:** Commit.

---

### Task 4: Overlay + Alarm orchestration

**Files:** Create `src/overlay.rs`, `src/alarm.rs`

**Interfaces:**
- Consumes: `Sound` (Task 3), `Config`.
- Produces:
```rust
pub fn run_overlay() -> !   // GTK4 window, gtk4-layer-shell Layer::Overlay, anchored all edges, keyboard Exclusive;
                            // red/white every 250 ms, huge "WAKE UP!"; any click/key → exit(0)
#[derive(Debug, PartialEq, Eq)] pub enum Dismissed { Awake, Input, Timeout }
pub struct Alarm { /* overlay_cmd: Vec<OsString> (default: current_exe + "overlay") */ }
impl Alarm {
    pub fn run(&self, cfg: &Config, sound: &mut dyn Sound, still_asleep: &mut dyn FnMut() -> bool,
               clock: &dyn Fn() -> f64, sleep: &dyn Fn(Duration)) -> Dismissed;
}
```
- `run`: spawn overlay (failure to spawn is logged, not fatal); `sound.start_alarm()`; every 0.5 s: overlay exited with 0 → `Input`; `!still_asleep()` → `Awake`; `clock()` past `alarm_max_s` → `Timeout`. Always kill overlay + `stop_alarm()` before returning. Overlay exiting non-zero just means no flash; keep going.

- [ ] **Step 1: Tests** (fake `Sound` recording calls; fake clock/sleep): `stops_when_awake` (overlay `sleep 100`, `still_asleep` false on 3rd call → `Awake`, overlay killed, alarm stopped), `stops_on_overlay_exit_zero` (overlay `true` → `Input`), `times_out` (`alarm_max_s` 1 → `Timeout`), `alarm_keeps_sound_when_overlay_fails` (overlay `false` and also a nonexistent path → sound started, runs to `Timeout`) — Review Focus 4.
- [ ] **Step 2:** FAIL. **Step 3:** Implement. **Step 4:** PASS.
- [ ] **Step 5: Manual:** `cargo run -- test-alarm` flashes over all windows on COSMIC and click dismisses. If `libgtk4-layer-shell` is missing, **ask the user** before `apt install`.
- [ ] **Step 6:** Commit.

---

### Task 5: Idle inhibit

**Files:** Create `src/inhibit.rs`

**Interfaces — Produces:**
```rust
pub trait Inhibit: Send { fn hold(&mut self); fn release(&mut self); }  // both idempotent
pub struct DbusInhibit { /* zbus blocking connection, Option<u32> cookie */ }
    // org.freedesktop.ScreenSaver /org/freedesktop/ScreenSaver Inhibit("wake-up-buddy", "watching for dozing") / UnInhibit(cookie)
    // if that interface is absent: fall back to spawning `systemd-inhibit --what=idle --who=wake-up-buddy --why=watching sleep infinity`, killed on release
```

- [ ] **Step 1: Tests** with a trait-level fake backend (`InhibitBackend { inhibit() -> u32, uninhibit(u32) }`): `hold_twice_inhibits_once`, `release_uses_cookie`, `release_without_hold_does_nothing`.
- [ ] **Step 2:** FAIL. **Step 3:** Implement. **Step 4:** PASS.
- [ ] **Step 5: Manual on COSMIC, with the user's OK** to set idle-lock to 1 min temporarily: hold → no lock after 2 min; release → locks. Restore his setting. Record which mechanism worked in the spec.
- [ ] **Step 6:** Commit.

---

### Task 6: Metrics, photo, watcher loop

**Files:** Create `src/metrics.rs`, `src/snapshot.rs`, `src/watcher.rs`

**Interfaces:**
- Consumes: Tasks 0–5.
- Produces:
```rust
pub struct Metrics { /* dir: PathBuf, write lock: Mutex<()> */ }
impl Metrics {
    pub fn open(dir: &Path) -> anyhow::Result<Self>;   // create_dir_all; headers written when a file is created
    // checks-YYYY-MM.csv: ts,verdict,ear,pitch,interval_s   (empty cell for None)
    pub fn record_check(&self, ts: NaiveDateTime, v: Verdict, ear: Option<f32>, pitch: Option<f32>, interval_s: f32);
    // alarms.csv: ts,trigger,dismissed,seconds_to_wake,photo   — written once, after dismissal
    pub fn record_alarm(&self, ts: NaiveDateTime, t: Trigger, d: &Dismissed, seconds_to_wake: f32, photo: Option<&str>);
    // events.csv: ts,kind,detail
    pub fn record_event(&self, ts: NaiveDateTime, kind: &str, detail: &str);
    pub fn today_summary(&self, day: NaiveDate) -> Summary;      // { checks, present_minutes, suspicious, alarms } (Serialize)
    pub fn alarms_by_hour(&self, since: NaiveDate) -> [u32; 24];
    pub fn recent_alarms(&self, limit: usize) -> Vec<AlarmRow>;   // ts, trigger, dismissed, seconds_to_wake, photo (Serialize), newest first
    // queries read the CSVs on demand (only the month files they need); malformed rows are skipped, not fatal
}
pub fn save_snapshot(f: &Frame, dir: &Path, ts: NaiveDateTime) -> std::io::Result<PathBuf>  // create_dir_all; JPEG q90; YYYY-MM-DD_HHMMSS.jpg
pub trait Camera: Send { fn grab(&mut self, n: usize, span: Duration) -> Result<Vec<Frame>, CameraError>; }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)] pub enum Status { Watching, Away, Paused }
pub struct Watcher { /* cfg, detector, camera, analyser, alarm, sound, inhibit, metrics, clock, wall, pause_until */ }
impl Watcher {
    pub fn step(&mut self) -> Duration;     // one burst; returns time until next
    pub fn pause(&mut self, d: Duration);
    pub fn resume(&mut self);
    pub fn status(&self) -> Status;
    pub fn update_config(&mut self, cfg: Config);   // also detector.set_config; keepalive_enabled false → stop_keepalive() at once
}
pub type Shared = Arc<Mutex<Watcher>>;  // run loop: lock, step, unlock, sleep in ≤1 s slices checking a stop flag
```
- `step`: paused → release inhibit, stop keep-alive, return min(time left, 60 s); auto-resume (event `resumed`) when expired. `grab` error → event `camera_error`, release, stop keep-alive, return `interval_s`. Analyse; `record_check` with burst medians (None when Away). Away → release + stop keep-alive; else hold + start keep-alive (if enabled). `Alarm(trigger)` → if `snapshots_enabled`, `save_snapshot` of the face frame with lowest `ear` (error → event `snapshot_error`, photo None); `alarm.run` with `still_asleep` = grab 3 frames, track how long `detector.is_awake` has held, false once ≥ `dismiss_awake_s`; then `record_alarm` with trigger, dismissal, seconds to wake, photo. Frames dropped at end of `step`.

- [ ] **Step 1: Tests** (metrics in a `tempfile` dir; watcher with fakes for every trait):
  `today_summary_counts` (3 awake + 1 away + 1 suspicious at 30 s → checks 5, suspicious 1, present_minutes 2.0), `alarms_by_hour_buckets` (13:10, 13:50, 09:00 → [13]=2, [9]=1), `recent_alarms_newest_first`, `csv_files_have_headers_and_month_split` (checks on 31 Dec and 1 Jan land in two files, each with one header line), `malformed_row_is_skipped`, `away_releases_inhibit_and_keepalive`, `present_holds_inhibit_and_starts_keepalive`, `alarm_runs_and_records_dismissal`, `snapshot_off_saves_nothing`, `snapshot_on_saves_exactly_one_lowest_ear_frame` (frames tagged by pixel value; decoded JPEG matches the lowest-ear one within JPEG tolerance; exactly one file), `unwritable_snapshot_dir_still_alarms` (dir path is an existing file) — Review Focus 5, `camera_error_is_recorded_and_loop_continues` — Review Focus 3, `pause_releases_resources_and_expires`, `disabling_keepalive_stops_it_immediately_and_it_stays_off` (present → keep-alive on; `update_config` with it off → stopped; next present step → not restarted).
- [ ] **Step 2:** FAIL. **Step 3:** Implement. **Step 4:** PASS. **Step 5:** Commit.

---

### Task 7: Dashboard

**Files:** Create `src/dashboard.rs`, `src/dashboard.html`

**Interfaces:**
- Consumes: `Metrics`, `Shared` watcher, `Config`/`save_config`/`config_path`.
- Produces: `pub async fn serve(listener: tokio::net::TcpListener, state: AppState)`; `pub fn bind_addr(cfg: &Config) -> SocketAddr` (always `127.0.0.1:port`); `pub fn url(cfg: &Config) -> String`.
- Routes: `GET /` → embedded page; `GET /api/summary` → `{ status, today, by_hour (last 30 days), alarms }`; `GET /api/settings`, `POST /api/settings` (JSON `snapshots_enabled`, `snapshot_dir`, `interval_s`, `lunch_enabled`, `keepalive_enabled`) → validate (`interval_s` 5–600), create dir if missing, `save_config`, `watcher.update_config`; `GET /photos/:name` → only files directly in `snapshot_dir` whose name matches `^\d{4}-\d{2}-\d{2}_\d{6}\.jpg$`.
- Page: one HTML file, plain CSS/JS; four tiles (checks, time at desk, suspicious, alarms); 24-bar inline SVG chart with 13–15 shaded; alarm list with thumbnails; settings form. Polls `/api/summary` every 30 s.

- [ ] **Step 1: Tests** (`#[tokio::test]`, listener on port 0, temp dirs): `bind_addr_is_localhost`, `summary_json_shape`, `settings_post_saves_and_applies` (config file updated, dir created, watcher config changed), `settings_rejects_bad_interval` (0 → 400), `photo_served_from_snapshot_dir`, `photo_path_traversal_rejected` (`/photos/..%2Fconfig.toml`, `/photos/x.png` → 404), `page_has_no_external_urls` (no `http://`/`https://` in `dashboard.html`).
- [ ] **Step 2:** FAIL. **Step 3:** Implement. **Step 4:** PASS.
- [ ] **Step 5: Manual:** run with seeded metrics, open in the browser pane, screenshot for the user.
- [ ] **Step 6:** Commit.

---

### Task 8: Tray, `run` command, service, end-to-end tuning

**Files:** Create `src/tray.rs`, `systemd/wake-up-buddy.service`, `README.md`; Modify `src/main.rs`

**Interfaces:**
- Consumes: everything.
- Produces: `wake-up-buddy run` (default subcommand).

- [ ] **Step 1:** `run`: load config, open metrics (event `started`), build real components, start watcher thread, start tokio runtime with dashboard, start `ksni` tray: title/status, items **Open dashboard** (`xdg-open url`), **Pause 1 hour**, **Resume**, **Test alarm**, **Quit** (stop flag; release inhibit; stop keep-alive). Icon colour by `Status`.
- [ ] **Step 2:** `cargo build --release`; check `ldd target/release/wake-up-buddy` lists only system libs (no onnxruntime .so). Unit file: `ExecStart=%h/.local/bin/wake-up-buddy run`, `Restart=on-failure`, `After=graphical-session.target`, `WantedBy=graphical-session.target`. README: install = copy binary to `~/.local/bin`, copy unit to `~/.config/systemd/user/`, `systemctl --user enable --now wake-up-buddy`. **Ask the user** before enabling.
- [ ] **Step 3: Manual end-to-end with the user at his desk facing the work laptop** (his OK first):
  - tray shows on the COSMIC panel; every menu item works; dashboard opens;
  - 10 min normal work → no alarm; 2 min looking down at notes/phone → no alarm (Review Focus 1);
  - eyes closed and still → alarm within ~40 s; eyes open ~3 s stops it;
  - walk away → status Away; Linux screen locks after its normal idle time;
  - keep-alive running 20 min → alarm heard from the start on the soundbar;
  - photos on → one alarm leaves exactly one photo, shown in the dashboard; photos off → none.
  Tune `ear_closed_ratio`, `head_down_deg`, `still_max`; record final values in the spec.
- [ ] **Step 4:** `cargo test` all pass; `cargo clippy -- -D warnings` clean.
- [ ] **Step 5:** Commit.
