//! The desktop window: status, today's numbers, alarms by hour, the alarm
//! list with photos, and settings. Runs as `wake-up-buddy window`, its own
//! process, reading the CSV files and config directly.

use crate::config::{save_config, validate, AlarmSound, Config};
use crate::detector::{Live, Verdict};
use crate::metrics::{AlarmRow, Metrics, Summary};
use crate::watcher::Status;
use eframe::egui::{self, Align2, Color32, FontId, RichText, Sense, Vec2};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

const ACCENT: Color32 = Color32::from_rgb(0xE0, 0x10, 0x10);
const REFRESH: Duration = Duration::from_secs(5);
const COFFEE_URL: &str = "https://www.buymeacoffee.com/jonesie";
/// Width of the label column in the settings, so the sub-sections line up.
const LABEL_W: f32 = 150.0;
const BLUE: Color32 = Color32::from_rgb(0x25, 0x63, 0xEB);

pub fn run_window(open: Option<String>) -> anyhow::Result<()> {
    crate::icon::install_desktop_entry();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Wake Up Buddy")
            .with_app_id("wake-up-buddy")
            .with_icon(crate::icon::window_icon())
            .with_inner_size([760.0, 852.0])
            .with_resizable(false)
            .with_min_inner_size([760.0, 852.0])
            .with_max_inner_size([760.0, 852.0])
            // COSMIC's own title bar always offers maximize; draw ours instead.
            .with_decorations(false),
        ..Default::default()
    };
    eframe::run_native("Wake Up Buddy", options, Box::new(|_cc| Ok(Box::new(App::new(open)?))))
        .map_err(|e| anyhow::anyhow!("window: {e}"))
}

struct App {
    metrics: Metrics,
    cfg_path: PathBuf,
    saved: Config,
    draft: Config,
    folder_text: String,
    sleepy_text: (String, String),
    work_text: (String, String),
    status: Option<Status>,
    live: Option<(Live, Duration)>,
    outputs: Vec<(String, String)>,
    training: Option<crate::train::TrainResult>,
    train_status: Option<String>,
    today: Summary,
    by_hour: [u32; 24],
    alarms: Vec<AlarmRow>,
    photos: HashMap<String, Option<egui::TextureHandle>>,
    last_refresh: Option<Instant>,
    msg: Option<(String, bool)>,
    /// A voice being downloaded in the background.
    downloading: Option<(String, std::process::Child)>,
    has_piper: bool,
    /// Section to open on start instead of the usual (`window --open`).
    open: Option<String>,
    /// Debug speech: not a saved setting, it goes off when the app restarts.
    debug_speech: bool,
}

impl App {
    fn new(open: Option<String>) -> anyhow::Result<Self> {
        let cfg_path = crate::config::config_path();
        let saved = crate::config::load_config(&cfg_path).unwrap_or_default();
        Ok(Self {
            metrics: Metrics::open(&crate::metrics::default_dir())?,
            cfg_path,
            folder_text: saved.snapshot_dir.display().to_string(),
            sleepy_text: (hhmm(saved.sleepy_start), hhmm(saved.sleepy_end)),
            work_text: (hhmm(saved.work_start), hhmm(saved.work_end)),
            draft: saved.clone(),
            saved,
            status: None,
            live: None,
            outputs: crate::audio::list_outputs(),
            training: crate::train::read_result(&crate::train::result_path()),
            train_status: None,
            today: Summary { checks: 0, present_minutes: 0.0, suspicious: 0, alarms: 0 },
            by_hour: [0; 24],
            alarms: vec![],
            photos: HashMap::new(),
            last_refresh: None,
            msg: None,
            downloading: None,
            has_piper: crate::speech::piper().is_some(),
            open,
            debug_speech: crate::sync::debug_speech_on(&crate::sync::debug_speech_path()),
        })
    }

    fn refresh(&mut self) {
        let today = chrono::Local::now().date_naive();
        self.outputs = crate::audio::list_outputs();
        self.training = crate::train::read_result(&crate::train::result_path());
        self.status = crate::sync::read_status(&crate::sync::status_path(), SystemTime::now());
        self.today = self.metrics.today_summary(today);
        self.by_hour = self.metrics.alarms_by_hour(today - chrono::Days::new(30));
        self.alarms = self.metrics.recent_alarms(50);
        self.last_refresh = Some(Instant::now());
    }

    fn save(&mut self) {
        let mut c = self.draft.clone();
        let t = self.folder_text.trim();
        c.snapshot_dir = match t.strip_prefix("~/") {
            Some(rest) => dirs::home_dir().unwrap_or_default().join(rest),
            None => PathBuf::from(t),
        };
        c.alarm_message = c.alarm_message.trim().to_string();
        for (what, text, slot) in [
            ("Work hours", &self.work_text.0, &mut c.work_start),
            ("Work hours", &self.work_text.1, &mut c.work_end),
            ("Sleepy time", &self.sleepy_text.0, &mut c.sleepy_start),
            ("Sleepy time", &self.sleepy_text.1, &mut c.sleepy_end),
        ] {
            match chrono::NaiveTime::parse_from_str(text.trim(), "%H:%M") {
                Ok(t) => *slot = t,
                Err(_) => {
                    self.msg = Some((format!("{what}: \"{}\" isn't a time like 13:00.", text.trim()), true));
                    return;
                }
            }
        }
        if let Err(e) = validate(&c) {
            self.msg = Some((e, true));
            return;
        }
        if c.snapshots_enabled
            && let Err(e) = std::fs::create_dir_all(&c.snapshot_dir) {
                self.msg = Some((format!("Can't create the photo folder: {e}"), true));
                return;
            }
        match save_config(&c, &self.cfg_path) {
            Ok(()) => {
                self.folder_text = c.snapshot_dir.display().to_string();
                self.sleepy_text = (hhmm(c.sleepy_start), hhmm(c.sleepy_end));
                self.work_text = (hhmm(c.work_start), hhmm(c.work_end));
                self.saved = c.clone();
                self.draft = c;
                self.photos.clear();
                self.msg = Some(("Saved. Wake Up Buddy will use it within a few seconds.".into(), false));
            }
            Err(e) => self.msg = Some((format!("Couldn't save: {e}"), true)),
        }
    }

    /// Voice picker: natural voices download on first use (about 60 MB).
    fn voice_row(&mut self, ui: &mut egui::Ui) {
        if let Some((id, child)) = &mut self.downloading
            && let Ok(Some(st)) = child.try_wait() {
                if !st.success() || (!id.is_empty() && !crate::speech::is_downloaded(id)) {
                    self.msg = Some((format!("Couldn't download {}. Check the internet connection.", crate::speech::label(id)), true));
                }
                self.downloading = None;
            }
        ui.horizontal(|ui| {
            let mark = |id: &str| if id.is_empty() || crate::speech::is_downloaded(id) { "" } else { "  ⬇" };
            let current = format!("{}{}", crate::speech::label(&self.draft.voice), mark(&self.draft.voice));
            egui::ComboBox::from_id_salt("voice").width(260.0).selected_text(current).show_ui(ui, |ui| {
                ui.selectable_value(&mut self.draft.voice, String::new(), crate::speech::ROBOT_LABEL);
                if self.has_piper {
                    for v in crate::speech::VOICES {
                        ui.selectable_value(&mut self.draft.voice, v.id.to_string(), format!("{}{}", v.label, mark(v.id)));
                    }
                }
            });
            let id = self.draft.voice.clone();
            match &self.downloading {
                Some((d, _)) => {
                    ui.spinner();
                    ui.label(if d.is_empty() || crate::speech::is_downloaded(d) {
                        "Speaking…".to_string()
                    } else {
                        format!("Downloading {} (60 MB)…", crate::speech::label(d))
                    });
                }
                None => {
                    if ui.button("▶ Try it").on_hover_text("Downloads the voice first if needed").clicked()
                        && let Ok(exe) = std::env::current_exe()
                        && let Ok(c) = std::process::Command::new(exe)
                            .args(["say", "--voice", &id, "--device", &self.draft.audio_device, "Wake up, sleepy head. Head down, 1 of 3."])
                            .spawn()
                    {
                        self.downloading = Some((id, c));
                    }
                }
            }
            if self.draft.voice.is_empty() && !self.draft.audio_device.is_empty() {
                ui.label(RichText::new("plays on the system default output").weak().small());
            }
        })
        .response
        .on_hover_text(if self.has_piper {
            "The voice for training prompts and debug speech. ⬇ means it downloads (about 60 MB) the first time you try it. Click Save to use it.\nThe robot voice always plays on the system default output, not the sound output chosen above."
        } else {
            "Natural voices need Piper: pipx install piper-tts"
        });
    }

    fn training_panel(&mut self, ui: &mut egui::Ui) {
        egui::Frame::group(ui.style()).inner_margin(12.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label("Show Wake Up Buddy what you look like awake and asleep. It talks you through it and takes about a minute: 20 seconds sitting normally, then 20 seconds pretending to be asleep (head down, eyes shut, still) while it counts down out loud. Only numbers are kept, never pictures.");
            ui.add_space(6.0);
            if let Some(st) = &self.train_status {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new(st).strong());
                });
                return;
            }
            if ui.add(egui::Button::new(RichText::new("  Start training  ").strong().color(Color32::WHITE)).fill(BLUE).min_size(Vec2::new(140.0, 30.0))).clicked()
                && let Ok(exe) = std::env::current_exe() {
                    let _ = std::process::Command::new(exe).arg("train").spawn();
                    self.train_status = Some("Starting…".into());
                }
            let Some(t) = self.training.clone() else { return };
            ui.add_space(10.0);
            ui.label(RichText::new(format!("Last training, {}", t.at)).strong());
            let deg = |p: Option<f32>| p.map_or("—".into(), |p| format!("{p:.0}°"));
            let ear = |e: Option<f32>| e.map_or("—".into(), |e| format!("{e:.2}"));
            egui::Grid::new("train").num_columns(3).spacing([16.0, 4.0]).show(ui, |ui| {
                for h in ["", "Awake", "Asleep"] {
                    ui.label(RichText::new(h).weak());
                }
                ui.end_row();
                ui.label("Head angle");
                ui.label(deg(t.awake.pitch));
                ui.label(deg(t.asleep.pitch));
                ui.end_row();
                ui.label("Eye openness");
                ui.label(ear(t.awake.ear));
                ui.label(ear(t.asleep.ear));
                ui.end_row();
                ui.label("Face seen");
                ui.label(format!("{} of {} frames", t.awake.faces, t.awake.frames));
                ui.label(format!("{} of {} frames", t.asleep.faces, t.asleep.frames));
                ui.end_row();
            });
            ui.add_space(6.0);
            match &t.suggestion {
                Err(e) => {
                    ui.label(RichText::new(e).color(ACCENT));
                }
                Ok(sg) => {
                    ui.label(format!(
                        "Suggested: head down means {:.0}° below normal (now {:.0}°), still means under {:.0}% movement (now {:.0}%){}.",
                        sg.slump_head_deg,
                        self.saved.slump_head_deg,
                        sg.slump_move_max * 100.0,
                        self.saved.slump_move_max * 100.0,
                        sg.ear_closed_ratio.map_or(String::new(), |r| format!(", eyes closed under {:.0}% of normal (now {:.0}%)", r * 100.0, self.saved.ear_closed_ratio * 100.0)),
                    ));
                    for n in &sg.notes {
                        ui.label(RichText::new(n).weak());
                    }
                    let applied = self.saved.trained_pitch == Some(sg.normal_pitch) && self.saved.slump_head_deg == sg.slump_head_deg;
                    ui.add_space(4.0);
                    if applied {
                        ui.label(RichText::new("✔ In use. Your normal head angle is remembered across restarts.").color(Color32::from_rgb(0x2E, 0xA0, 0x43)));
                    } else if ui.add(egui::Button::new(RichText::new("  Apply  ").strong().color(Color32::WHITE)).fill(BLUE).min_size(Vec2::new(96.0, 30.0))).clicked() {
                        let c = sg.apply(&self.saved);
                        match crate::config::save_config(&c, &self.cfg_path) {
                            Ok(()) => {
                                self.draft = Config { trained_pitch: c.trained_pitch, trained_ear: c.trained_ear, slump_head_deg: c.slump_head_deg, ear_closed_ratio: c.ear_closed_ratio, slump_move_max: c.slump_move_max, ..self.draft.clone() };
                                self.saved = c;
                                self.msg = Some(("Training applied. Wake Up Buddy will use it within a few seconds.".into(), false));
                            }
                            Err(e) => self.msg = Some((format!("Couldn't save: {e}"), true)),
                        }
                    }
                }
            }
        });
    }

    fn photo(&mut self, ctx: &egui::Context, name: &str) -> Option<egui::TextureHandle> {
        if let Some(t) = self.photos.get(name) {
            return t.clone();
        }
        let tex = image::open(self.saved.snapshot_dir.join(name)).ok().map(|img| {
            let img = img.thumbnail(320, 180).to_rgb8();
            let size = [img.width() as usize, img.height() as usize];
            ctx.load_texture(name, egui::ColorImage::from_rgb(size, img.as_raw()), egui::TextureOptions::LINEAR)
        });
        self.photos.insert(name.to_string(), tex.clone());
        tex
    }
}

fn hhmm(t: chrono::NaiveTime) -> String {
    t.format("%H:%M").to_string()
}

fn status_text(s: Option<Status>) -> (&'static str, Color32) {
    match s {
        Some(Status::Watching) => ("Watching", Color32::from_rgb(0x1E, 0x9E, 0x4A)),
        Some(Status::Away) => ("You're away", Color32::GRAY),
        Some(Status::Paused) => ("Paused", Color32::from_rgb(0xD0, 0x8A, 0x00)),
        Some(Status::OffHours) => ("Outside work hours", Color32::GRAY),
        None => ("Not running", Color32::from_rgb(0xB0, 0x30, 0x30)),
    }
}

fn why(t: &str) -> &str {
    match t {
        "eyes" => "Eyes closed",
        "head" => "Head nodded",
        "face_lost" => "Slumped out of view",
        o => o,
    }
}

fn stopped_by(d: &str) -> &str {
    match d {
        "awake" => "Waking up",
        "click" => "A click",
        "timeout" => "Timing out",
        o => o,
    }
}

fn minutes(m: f32) -> String {
    let m = m.round() as u32;
    if m >= 60 {
        format!("{}h {}m", m / 60, m % 60)
    } else {
        format!("{m}m")
    }
}

fn tile(ui: &mut egui::Ui, value: String, label: &str, width: f32) {
    egui::Frame::group(ui.style()).inner_margin(12.0).show(ui, |ui| {
        ui.set_width(width);
        ui.label(RichText::new(value).size(28.0).strong());
        ui.label(RichText::new(label).weak());
    });
}

fn chart(ui: &mut egui::Ui, counts: &[u32; 24], cfg: &Config) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 170.0), Sense::hover());
    let p = ui.painter_at(rect);
    let text = ui.visuals().weak_text_color();
    let (left, bottom) = (rect.left() + 24.0, rect.bottom() - 18.0);
    let bw = (rect.right() - left) / 24.0;
    let max = counts.iter().copied().max().unwrap_or(0).max(1) as f32;
    if cfg.sleepy_enabled {
        use chrono::Timelike;
        let hour = |t: chrono::NaiveTime| t.hour() as f32 + t.minute() as f32 / 60.0;
        let (a, b) = (hour(cfg.sleepy_start), hour(cfg.sleepy_end));
        let spans = if a < b { vec![(a, b)] } else { vec![(a, 24.0), (0.0, b)] };
        for (a, b) in spans {
            let r = egui::Rect::from_min_max(egui::pos2(left + a * bw, rect.top()), egui::pos2(left + b * bw, bottom));
            p.rect_filled(r, 4.0, ui.visuals().faint_bg_color.gamma_multiply(2.5));
        }
    }
    for (h, &n) in counts.iter().enumerate() {
        let x = left + h as f32 * bw;
        if n > 0 {
            let bh = (bottom - rect.top() - 10.0) * n as f32 / max;
            let bar = egui::Rect::from_min_max(egui::pos2(x + 3.0, bottom - bh), egui::pos2(x + bw - 3.0, bottom));
            p.rect_filled(bar, 3.0, ACCENT);
        }
        if h % 3 == 0 {
            p.text(egui::pos2(x + bw / 2.0, bottom + 3.0), Align2::CENTER_TOP, h.to_string(), FontId::proportional(11.0), text);
        }
    }
    p.text(egui::pos2(rect.left(), rect.top()), Align2::LEFT_TOP, format!("{}", max as u32), FontId::proportional(11.0), text);
}

/// Our own title bar: drag to move, minimise and close, no maximise.
fn pct(x: f32) -> String {
    format!("{:.0}%", x * 100.0)
}

fn verdict_text(v: Option<Verdict>) -> (&'static str, Color32) {
    match v {
        Some(Verdict::Awake) => ("Awake", Color32::from_rgb(0x2E, 0xA0, 0x43)),
        Some(Verdict::Doubtful) => ("Head down and still", Color32::from_rgb(0xD9, 0x8E, 0x04)),
        Some(Verdict::Suspicious) => ("Eyes look closed", Color32::from_rgb(0xD9, 0x8E, 0x04)),
        Some(Verdict::Away) => ("No face", Color32::GRAY),
        None => ("—", Color32::GRAY),
    }
}

/// What the last check saw, next to the settings it was judged by.
fn live_panel(ui: &mut egui::Ui, live: Option<&(Live, Duration)>, status: Option<Status>, cfg: &Config) {
    egui::Frame::group(ui.style()).inner_margin(12.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let Some((l, age)) = live else {
            ui.label(RichText::new("No checks yet. The watcher writes these after each check.").weak());
            return;
        };
        if status != Some(Status::Watching) {
            ui.label(RichText::new(format!("Not watching right now. Last check at {}:", l.checked_at)).weak());
            ui.add_space(4.0);
        }
        let weak = |t: String| RichText::new(t).weak();
        egui::Grid::new("live").num_columns(4).spacing([14.0, 6.0]).show(ui, |ui| {
            ui.label("Face");
            ui.label(format!("in {} of {} frames", l.faces, l.frames));
            ui.label("Typing on this computer");
            ui.label(if l.typing { "yes (counts as awake)" } else { "no" });
            ui.end_row();

            ui.label("Head angle");
            ui.label(l.pitch.map_or("—".into(), |p| format!("{p:.0}°")));
            ui.label("Normal");
            match l.normal {
                Some(n) => ui.label(format!("{n:.0}°")).on_hover_text(format!("Learned from {} awake checks", l.normal_samples)),
                None => ui.label(weak("learning…".into())),
            };
            ui.end_row();

            ui.label("Head down?");
            match (l.pitch, l.normal) {
                (Some(p), Some(n)) => {
                    let below = n - p;
                    let down = below > cfg.slump_head_deg;
                    let t = format!("{} — {below:.0}° below normal (needs {:.0}°)", if down { "yes" } else { "no" }, cfg.slump_head_deg);
                    ui.label(if down { RichText::new(t).color(Color32::from_rgb(0xD9, 0x8E, 0x04)) } else { RichText::new(t) });
                }
                _ => {
                    ui.label(weak("can't tell yet".into()));
                }
            }
            ui.label("Head-down checks");
            ui.label(format!("{} of {}", l.slump_count, cfg.slump_checks));
            ui.end_row();

            ui.label("Movement in snapshot");
            match l.move_in_snapshot {
                Some(m) => {
                    let still = m <= cfg.slump_move_max;
                    ui.label(format!("{} — {} (still under {})", pct(m), if still { "still" } else { "moving" }, pct(cfg.slump_move_max)))
                }
                None => ui.label("—"),
            }
            .on_hover_text("How far the nose moved during the 1-second snapshot, as a share of the gap between the eyes");
            ui.label("Since last check");
            ui.label(l.move_since_last.map_or("—".into(), pct))
                .on_hover_text(format!("Over {} resets the head-down count", pct(cfg.slump_move_max)));
            ui.end_row();

            ui.label("Eye openness");
            ui.label(l.ear.map_or("—".into(), |e| format!("{e:.2} (closed under {:.2})", l.ear_closed_below)));
            ui.label("Result");
            let (t, c) = verdict_text(l.verdict);
            ui.label(RichText::new(t).color(c).strong());
            ui.end_row();

            ui.label("Last check");
            ui.label(format!("{} ({} s ago)", l.checked_at, age.as_secs()));
            ui.label("Next check");
            let left = l.next_check_s - age.as_secs_f32();
            ui.label(if status == Some(Status::Watching) && left > 0.0 { format!("in {left:.0} s") } else { "—".into() });
            ui.end_row();
        });
    });
}

fn title_bar(ui: &mut egui::Ui) {
    let height = 32.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::click_and_drag());
    let p = ui.painter();
    p.rect_filled(rect, 0.0, ui.visuals().extreme_bg_color);
    p.text(rect.center(), egui::Align2::CENTER_CENTER, "Wake Up Buddy", egui::FontId::proportional(14.0), ui.visuals().strong_text_color());
    if resp.drag_started() {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
    let button = |ui: &mut egui::Ui, x: f32, label: &str| {
        let r = egui::Rect::from_center_size(egui::pos2(x, rect.center().y), egui::vec2(28.0, 24.0));
        ui.put(r, egui::Button::new(RichText::new(label).size(14.0)).frame(false))
    };
    if button(ui, rect.right() - 20.0, "✕").on_hover_text("Close").clicked() {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
    }
    if button(ui, rect.right() - 52.0, "—").on_hover_text("Minimise").clicked() {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Minimized(true));
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if self.last_refresh.is_none_or(|t| t.elapsed() >= REFRESH) {
            self.refresh();
        }
        self.live = crate::sync::read_live(&crate::sync::live_path(), SystemTime::now());
        let st = crate::train::status_path();
        let fresh = std::fs::metadata(&st).and_then(|m| m.modified()).is_ok_and(|m| m.elapsed().unwrap_or_default() < Duration::from_secs(15));
        let was_training = self.train_status.is_some();
        self.train_status = if fresh { std::fs::read_to_string(&st).ok() } else { None };
        if was_training && self.train_status.is_none() {
            self.training = crate::train::read_result(&crate::train::result_path());
        }
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        title_bar(ui);
        let ctx = ui.ctx().clone();
        egui::Frame::central_panel(ui.style()).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.heading(RichText::new("Wake Up Buddy").size(24.0).strong());
                    let (t, c) = status_text(self.status);
                    ui.label(RichText::new(format!("● {t}")).color(c).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(concat!("v", env!("CARGO_PKG_VERSION"))).weak());
                    });
                });
                ui.add_space(10.0);

                let w = (ui.available_width() - 3.0 * 18.0) / 4.0 - 24.0;
                ui.horizontal(|ui| {
                    tile(ui, self.today.checks.to_string(), "checks today", w);
                    tile(ui, minutes(self.today.present_minutes), "time at desk", w);
                    tile(ui, self.today.suspicious.to_string(), "near misses", w);
                    tile(ui, self.today.alarms.to_string(), "alarms today", w);
                });
                ui.add_space(14.0);

                // Until training has been applied, open the setup sections.
                let first_run = self.saved.trained_pitch.is_none();
                let open = self.open.clone();
                let open_at_start = |name: &str| open.as_deref().map_or(first_run, |o| o == name);
                egui::CollapsingHeader::new(RichText::new("Training").strong()).default_open(open_at_start("training")).show(ui, |ui| {
                    self.training_panel(ui);
                });
                ui.add_space(14.0);

                egui::CollapsingHeader::new(RichText::new("Settings").strong()).default_open(open_at_start("settings")).show(ui, |ui| {
                    egui::Frame::group(ui.style()).inner_margin(12.0).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        egui::Grid::new("settings_times").num_columns(2).min_col_width(LABEL_W).spacing([16.0, 10.0]).show(ui, |ui| {
                            ui.label("Check every");
                            ui.add(egui::DragValue::new(&mut self.draft.interval_s).range(5.0..=600.0).speed(1.0).suffix(" s"));
                            ui.end_row();

                            ui.label("Work hours");
                            ui.horizontal(|ui| {
                                ui.checkbox(&mut self.draft.work_enabled, "");
                                ui.add_enabled_ui(self.draft.work_enabled, |ui| {
                                    ui.label("from");
                                    ui.add(egui::TextEdit::singleline(&mut self.work_text.0).desired_width(48.0));
                                    ui.label("to");
                                    ui.add(egui::TextEdit::singleline(&mut self.work_text.1).desired_width(48.0));
                                    ui.label(RichText::new("off outside these times").weak());
                                });
                            });
                            ui.end_row();

                            ui.label("Sleepy time");
                            ui.horizontal(|ui| {
                                ui.checkbox(&mut self.draft.sleepy_enabled, "");
                                ui.add_enabled_ui(self.draft.sleepy_enabled, |ui| {
                                    ui.label("from");
                                    ui.add(egui::TextEdit::singleline(&mut self.sleepy_text.0).desired_width(48.0));
                                    ui.label("to");
                                    ui.add(egui::TextEdit::singleline(&mut self.sleepy_text.1).desired_width(48.0));
                                    ui.label("check every");
                                    ui.add(egui::DragValue::new(&mut self.draft.sleepy_interval_s).range(5.0..=600.0).speed(1.0).suffix(" s"));
                                });
                            });
                            ui.end_row();
                        });
                        ui.add_space(12.0);
                        ui.label(RichText::new("Audio").strong());
                        ui.separator();
                        ui.add_space(4.0);
                        egui::Grid::new("settings_audio").num_columns(2).min_col_width(LABEL_W).spacing([16.0, 10.0]).show(ui, |ui| {
                            ui.label("Alarm sound");
                            ui.horizontal(|ui| {
                                egui::ComboBox::from_id_salt("sound").selected_text(self.draft.alarm_sound.label()).show_ui(ui, |ui| {
                                    for k in AlarmSound::ALL {
                                        ui.selectable_value(&mut self.draft.alarm_sound, k, k.label());
                                    }
                                });
                                if ui.button("▶ Try it").on_hover_text("Plays it for 6 seconds with the flash").clicked()
                                    && let Ok(exe) = std::env::current_exe() {
                                        let _ = std::process::Command::new(exe)
                                            .args(["test-alarm", "--seconds", "6", "--sound", self.draft.alarm_sound.as_str(), "--message", self.draft.alarm_message.trim(), "--device", self.draft.audio_device.as_str()])
                                            .spawn();
                                    }
                            });
                            ui.end_row();

                        ui.label("Message on the flash");
                            ui.add(egui::TextEdit::singleline(&mut self.draft.alarm_message).char_limit(40).desired_width(260.0));
                            ui.end_row();

                            ui.label("Sound output");
                        ui.horizontal(|ui| {
                            let current = if self.draft.audio_device.is_empty() {
                                "System default".to_string()
                            } else {
                                self.outputs
                                    .iter()
                                    .find(|o| o.0 == self.draft.audio_device)
                                    .map_or(format!("{} (not connected)", self.draft.audio_device), |o| o.1.clone())
                            };
                            egui::ComboBox::from_id_salt("output").width(380.0).selected_text(current).show_ui(ui, |ui| {
                                ui.selectable_value(&mut self.draft.audio_device, String::new(), "System default");
                                for (name, desc) in &self.outputs {
                                    ui.selectable_value(&mut self.draft.audio_device, name.clone(), desc);
                                }
                            });
                        })
                        .response
                        .on_hover_text("Where the alarm and the speaker keep-alive play. Pick one that doesn't go to sleep, like HDMI.");
                        ui.end_row();

                        ui.label("Voice");
                        self.voice_row(ui);
                        ui.end_row();

                            ui.label("Camera click");
                            ui.checkbox(&mut self.draft.shutter_enabled, "Click each time the camera looks")
                                .on_hover_text("A camera click at every check, so you know when it's looking. Nothing is kept unless photos are on and the alarm rings.");
                            ui.end_row();

                            ui.label("Debug");
                            if ui.checkbox(&mut self.debug_speech, "Say tracking changes out loud")
                                .on_hover_text("Speaks after each check when something changes: \"Awake\", \"Head down, 1 of 3\", \"No face\"…\nTakes effect now, without Save, and switches off when Wake Up Buddy restarts.")
                                .changed()
                            {
                                crate::sync::set_debug_speech(&crate::sync::debug_speech_path(), self.debug_speech);
                            }
                            ui.end_row();
                        });
                        ui.add_space(12.0);
                        ui.label(RichText::new("Monitoring").strong());
                        ui.separator();
                        ui.add_space(4.0);
                        egui::Grid::new("settings_monitoring").num_columns(2).min_col_width(LABEL_W).spacing([16.0, 10.0]).show(ui, |ui| {
                            ui.label("Head down and still");
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(&mut self.draft.slump_head_deg).range(3.0..=40.0).speed(0.5).suffix("°"));
                                ui.label("below normal, ring after");
                                ui.add(egui::DragValue::new(&mut self.draft.slump_checks).range(2..=10));
                                ui.label("checks in a row,");
                                ui.add(egui::DragValue::new(&mut self.draft.slump_followup_s).range(5.0..=120.0).speed(1.0).suffix(" s"));
                                ui.label("apart");
                            });
                            ui.end_row();

                            ui.label("");
                            ui.checkbox(&mut self.draft.keepalive_enabled, "Keep speakers awake");
                            ui.end_row();

                            ui.label("");
                            ui.checkbox(&mut self.draft.snapshots_enabled, "Keep a photo of each doze");
                            ui.end_row();

                            ui.label("Photo folder");
                            ui.horizontal(|ui| {
                                ui.add(egui::TextEdit::singleline(&mut self.folder_text).desired_width(300.0));
                                if ui.button("Choose…").clicked()
                                    && let Some(dir) = rfd::FileDialog::new().set_directory(&self.saved.snapshot_dir).pick_folder() {
                                        self.folder_text = dir.display().to_string();
                                    }
                            });
                            ui.end_row();
                        });
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            let changed = self.draft != self.saved
                                || self.folder_text != self.saved.snapshot_dir.display().to_string()
                                || self.sleepy_text != (hhmm(self.saved.sleepy_start), hhmm(self.saved.sleepy_end))
                                || self.work_text != (hhmm(self.saved.work_start), hhmm(self.saved.work_end));
                            let save = egui::Button::new(RichText::new("  Save  ").strong().color(if changed { Color32::WHITE } else { ui.visuals().weak_text_color() }))
                                .fill(if changed { BLUE } else { ui.visuals().widgets.inactive.bg_fill })
                                .min_size(Vec2::new(96.0, 30.0));
                            if ui.add_enabled(changed, save).on_hover_text("Takes effect within a couple of seconds").clicked() {
                                self.save();
                            }
                            if let Some((m, err)) = &self.msg {
                                let c = if *err { ACCENT } else { ui.visuals().weak_text_color() };
                                ui.label(RichText::new(m).color(c));
                            }
                        });
                    });
                });
                ui.add_space(14.0);

                egui::CollapsingHeader::new(RichText::new("Live tracking").strong()).default_open(true).show(ui, |ui| {
                    live_panel(ui, self.live.as_ref(), self.status, &self.saved);
                });
                ui.add_space(14.0);

                egui::CollapsingHeader::new(RichText::new("Alarms by hour, last 30 days").strong()).default_open(true).show(ui, |ui| {
                    chart(ui, &self.by_hour, &self.saved);
                });
                ui.add_space(14.0);

                egui::CollapsingHeader::new(RichText::new("Alarms").strong()).default_open(true).show(ui, |ui| {
                    if self.alarms.is_empty() {
                        ui.label(RichText::new("No alarms yet.").weak());
                    } else {
                        let rows = self.alarms.clone();
                        egui::Grid::new("alarms").striped(true).spacing([16.0, 6.0]).show(ui, |ui| {
                            for h in ["When", "Why", "Stopped by", "Time to wake", "Photo"] {
                                ui.label(RichText::new(h).weak());
                            }
                            ui.end_row();
                            for a in &rows {
                                ui.label(&a.ts);
                                ui.label(why(&a.trigger));
                                ui.label(stopped_by(&a.dismissed));
                                ui.label(format!("{:.0} s", a.seconds_to_wake));
                                match a.photo.as_deref().and_then(|n| self.photo(&ctx, n).map(|t| (n.to_string(), t))) {
                                    Some((name, tex)) => {
                                        let img = egui::Image::new(&tex).max_height(56.0).sense(Sense::click());
                                        if ui.add(img).on_hover_text("Open the photo").clicked() {
                                            let path = self.saved.snapshot_dir.join(name);
                                            let _ = std::process::Command::new("xdg-open").arg(path).spawn();
                                        }
                                    }
                                    None => {
                                        ui.label("");
                                    }
                                }
                                ui.end_row();
                            }
                        });
                    }
                });
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Pause, resume and quit are in the tray icon's menu.").weak().small());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let coffee = egui::Button::new(RichText::new("☕ Buy me a coffee").strong().color(Color32::BLACK))
                            .fill(Color32::from_rgb(0xFF, 0xDD, 0x00));
                        if ui.add(coffee).on_hover_text(COFFEE_URL).clicked() {
                            let _ = std::process::Command::new("xdg-open").arg(COFFEE_URL).spawn();
                        }
                        ui.label(RichText::new(concat!("Wake Up Buddy v", env!("CARGO_PKG_VERSION"), " · MIT")).weak().small());
                    });
                });
            });
        });
    }
}
