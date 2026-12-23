mod activity;
mod train;
mod alarm;
mod audio;
mod camera;
mod config;
mod icon;
mod detector;
mod face;
mod inhibit;
mod metrics;
mod overlay;
mod snapshot;
mod speech;
mod sync;
mod tray;
mod watcher;
mod window;

use clap::{Parser, Subcommand};
use face::Analyser;
use std::time::{Duration, Instant};

#[derive(Parser)]
#[command(name = "wake-up-buddy", version, about = "Wakes you up if you doze off at your desk")]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Watch for dozing (the default): tray icon, window, alarms
    Run,
    /// Check the camera can see your face and eyes (prints numbers, saves nothing)
    AngleCheck {
        #[arg(long, default_value = "C920")]
        camera: String,
        #[arg(long, default_value_t = 20)]
        seconds: u64,
        /// Speak a series of poses through the speakers and report each one
        #[arg(long)]
        guided: bool,
    },
    /// Open the Wake Up Buddy window
    Window {
        /// Open only this section at the top: training or settings (for screenshots)
        #[arg(long, hide = true)]
        open: Option<String>,
    },
    /// Learn what you look like awake and asleep (about a minute, spoken prompts)
    Train,
    /// Say something in a voice (default: the one in settings)
    Say {
        text: String,
        /// Piper voice id, or "" for the robot voice
        #[arg(long)]
        voice: Option<String>,
        /// Sound output name ("" = system default)
        #[arg(long)]
        device: Option<String>,
    },
    /// Debug: play the camera click once
    #[command(hide = true)]
    TestShutter,
    /// Download a natural voice (about 60 MB)
    DownloadVoice { voice: String },
    /// Debug: print whether there's been keyboard/mouse input lately
    #[command(hide = true)]
    InputCheck {
        #[arg(long, default_value_t = 10)]
        seconds: u64,
    },
    /// Play the alarm (and flash the screen) so you can check it works
    TestAlarm {
        /// Sound only, no screen flash
        #[arg(long)]
        sound_only: bool,
        /// Play only the near-silent keep-alive for this many seconds instead
        #[arg(long)]
        keepalive_secs: Option<u64>,
        /// cat_paw, mother or nuclear (default: the one in settings)
        #[arg(long)]
        sound: Option<String>,
        #[arg(long, default_value_t = 10.0)]
        seconds: f32,
        /// Text on the flash (default: the one in settings)
        #[arg(long)]
        message: Option<String>,
        /// Sound output name (default: the one in settings; "" = system default)
        #[arg(long)]
        device: Option<String>,
    },
    /// Internal: show the flashing overlay (used by the alarm)
    #[command(hide = true)]
    Overlay {
        #[arg(long, default_value = "nuclear")]
        style: String,
        #[arg(long, default_value = "WAKE UP!")]
        message: String,
    },
    /// Debug only: save ONE frame with the detected face points drawn on it
    #[command(hide = true)]
    DebugFrame {
        #[arg(long, default_value = "C920")]
        camera: String,
        #[arg(long)]
        out: std::path::PathBuf,
    },
}

fn main() -> anyhow::Result<()> {
    match Cli::parse().cmd.unwrap_or(Cmd::Run) {
        Cmd::Run => run(),
        Cmd::Window { open } => window::run_window(open),
        Cmd::Train => train::run(&config::load_config(&config::config_path()).unwrap_or_default()),
        Cmd::Say { text, voice, device } => {
            let c = config::load_config(&config::config_path()).unwrap_or_default();
            speech::say(&voice.unwrap_or(c.voice), &device.unwrap_or(c.audio_device), &text);
            Ok(())
        }
        Cmd::TestShutter => {
            use audio::Sound;
            let c = config::load_config(&config::config_path()).unwrap_or_default();
            let mut s = audio::RodioSound::new(c.keepalive_amplitude, &c.audio_device)?;
            std::thread::sleep(Duration::from_millis(400));
            s.shutter();
            std::thread::sleep(Duration::from_millis(800));
            Ok(())
        }
        Cmd::DownloadVoice { voice } => speech::download(&voice),
        Cmd::InputCheck { seconds } => {
            let f = activity::start();
            for _ in 0..seconds {
                std::thread::sleep(Duration::from_secs(1));
                println!("recent input: {}", f.load(std::sync::atomic::Ordering::Relaxed));
            }
            Ok(())
        }
        Cmd::AngleCheck { camera, seconds, guided } => if guided { guided_check(&camera, seconds) } else { angle_check(&camera, seconds) },
        Cmd::DebugFrame { camera, out } => debug_frame(&camera, &out),
        Cmd::TestAlarm { sound_only, keepalive_secs, sound, seconds, message, device } => test_alarm(sound_only, keepalive_secs, sound.as_deref(), seconds, message, device),
        Cmd::Overlay { style, message } => overlay::run_overlay(config::AlarmSound::parse(&style).unwrap_or_default(), message),
    }
}

fn angle_check(camera: &str, seconds: u64) -> anyhow::Result<()> {
    let dev = camera::find_camera(camera)?;
    println!("camera: {}", dev.display());
    let mut analyser = face::OnnxAnalyser::new()?;
    let start = Instant::now();
    let half = Duration::from_secs(seconds) / 2;
    let (mut total, mut found) = (0u32, 0u32);
    let mut ears: [Vec<f32>; 2] = [vec![], vec![]];
    println!("{:>6}  {:>5}  {:>6}  {:>7}", "t(s)", "face", "ear", "pitch");
    while start.elapsed() < Duration::from_secs(seconds) {
        for f in camera::grab_burst(&dev, 5, Duration::from_secs(1))? {
            let t = start.elapsed();
            total += 1;
            match analyser.analyse(&f) {
                Some(r) => {
                    found += 1;
                    ears[usize::from(t >= half)].push(r.ear);
                    println!("{:>6.1}  {:>5}  {:>6.3}  {:>7.1}", t.as_secs_f32(), "yes", r.ear, r.pitch_deg);
                }
                None => println!("{:>6.1}  {:>5}", t.as_secs_f32(), "no"),
            }
        }
    }
    let mean = |v: &Vec<f32>| if v.is_empty() { f32::NAN } else { v.iter().sum::<f32>() / v.len() as f32 };
    println!("\nface found in {found}/{total} frames ({:.0}%)", 100.0 * found as f32 / total.max(1) as f32);
    println!("mean ear first half: {:.3}   second half: {:.3}", mean(&ears[0]), mean(&ears[1]));
    Ok(())
}

/// Speak each pose, give a moment to settle, then measure it.
fn guided_check(camera: &str, seconds: u64) -> anyhow::Result<()> {
    const POSES: [(&str, &str); 5] = [
        ("screen", "Look at your main screen normally."),
        ("closed", "Close your eyes and keep still, facing your main screen."),
        ("phone", "Look down at your phone, eyes open."),
        ("phone-still", "Keep reading your phone, eyes open, and hold still."),
        ("doze", "Let your head drop forward with your eyes closed, like you're dozing."),
    ];
    let dev = camera::find_camera(camera)?;
    let mut analyser = face::OnnxAnalyser::new()?;
    let say = |t: &str| {
        let _ = std::process::Command::new("spd-say").args(["-w", "-r", "-10", t]).status();
    };
    let med = |mut v: Vec<f32>| {
        if v.is_empty() {
            return f32::NAN;
        }
        v.sort_by(f32::total_cmp);
        v[v.len() / 2]
    };
    say("Wake Up Buddy camera check. Follow each instruction until you hear the next one.");
    let mut rows = vec![];
    for (name, prompt) in POSES {
        say(prompt);
        std::thread::sleep(Duration::from_secs(2));
        let start = Instant::now();
        let (mut ears, mut pitches, mut total, mut moves) = (vec![], vec![], 0, vec![]);
        while start.elapsed() < Duration::from_secs(seconds) {
            let mut noses = vec![];
            for f in camera::grab_burst(&dev, 5, Duration::from_secs(1))? {
                total += 1;
                if let Some(r) = analyser.analyse(&f) {
                    ears.push(r.ear);
                    pitches.push(r.pitch_deg);
                    noses.push((r.nose, r.eye_dist));
                }
            }
            let mut mx = 0.0f32;
            for a in &noses {
                for b in &noses {
                    mx = mx.max(((a.0 .0 - b.0 .0).powi(2) + (a.0 .1 - b.0 .1).powi(2)).sqrt() / a.1);
                }
            }
            if noses.len() >= 2 {
                moves.push(mx);
            }
        }
        let n = ears.len();
        let (lo, hi) = (ears.iter().copied().fold(f32::INFINITY, f32::min), ears.iter().copied().fold(f32::NEG_INFINITY, f32::max));
        rows.push(format!(
            "{name:<12} face {n:>2}/{total:<2}  ear med {:.3} (min {lo:.3} max {hi:.3})  pitch med {:>6.1}  burst movement med {:.3}",
            med(ears),
            med(pitches),
            med(moves)
        ));
    }
    say("All done. Thanks.");
    for r in rows {
        println!("{r}");
    }
    Ok(())
}

fn debug_frame(camera: &str, out: &std::path::Path) -> anyhow::Result<()> {
    let dev = camera::find_camera(camera)?;
    let mut a = face::OnnxAnalyser::new()?;
    let mut img = camera::grab_burst(&dev, 1, Duration::ZERO)?.remove(0).rgb;
    let Some(b) = a.detect(&img)? else { anyhow::bail!("no face detected") };
    let lm = a.landmarks(&img, b)?;
    let mut dot = |x: f32, y: f32, c: [u8; 3], r: i32| {
        for dy in -r..=r {
            for dx in -r..=r {
                let (px, py) = (x as i32 + dx, y as i32 + dy);
                if px >= 0 && py >= 0 && (px as u32) < img.width() && (py as u32) < img.height() {
                    img.put_pixel(px as u32, py as u32, image::Rgb(c));
                }
            }
        }
    };
    for i in 0..(b[2] as i32) {
        dot(b[0] + i as f32, b[1], [0, 0, 255], 0);
        dot(b[0] + i as f32, b[1] + b[3], [0, 0, 255], 0);
    }
    match &lm {
        Some(lm) => {
            for p in lm {
                dot(p[0], p[1], [0, 255, 0], 0);
            }
            for i in [33, 160, 158, 133, 153, 144, 362, 385, 387, 263, 373, 380] {
                dot(lm[i][0], lm[i][1], [255, 0, 0], 1);
            }
            let r = face::reading_from_landmarks(lm, img.width() as f32);
            println!("ear {:.3} pitch {:.1}", r.ear, r.pitch_deg);
        }
        None => println!("landmark model says: no face"),
    }
    img.save(out)?;
    println!("saved {}", out.display());
    Ok(())
}


fn test_alarm(sound_only: bool, keepalive_secs: Option<u64>, sound: Option<&str>, seconds: f32, message: Option<String>, device: Option<String>) -> anyhow::Result<()> {
    use audio::Sound;
    let mut cfg = config::load_config(&config::config_path()).unwrap_or_default();
    if let Some(name) = sound {
        cfg.alarm_sound = config::AlarmSound::parse(name).ok_or_else(|| anyhow::anyhow!("unknown sound {name:?}: use cat_paw, mother or nuclear"))?;
    }
    cfg.alarm_max_s = seconds;
    if let Some(m) = message.filter(|m| !m.trim().is_empty()) {
        cfg.alarm_message = m;
    }
    if let Some(d) = device {
        cfg.audio_device = d;
    }
    let mut s = audio::RodioSound::new(cfg.keepalive_amplitude, &cfg.audio_device)?;
    // Give the move to the chosen output a moment before the first sound.
    std::thread::sleep(Duration::from_millis(400));
    if let Some(secs) = keepalive_secs {
        s.start_keepalive();
        std::thread::sleep(Duration::from_secs(secs));
        s.stop_keepalive();
        return Ok(());
    }
    let alarm = if sound_only { alarm::Alarm { overlay_cmd: vec![], ..alarm::Alarm::default() } } else { alarm::Alarm::default() };
    let start = Instant::now();
    println!("{} for up to {seconds} s; click or press a key on the flash to stop it", cfg.alarm_sound.label());
    let d = alarm.run(&cfg, &mut s, &mut || true, &|| start.elapsed().as_secs_f64(), &std::thread::sleep);
    println!("dismissed: {}", d.as_str());
    Ok(())
}


fn run() -> anyhow::Result<()> {
    use std::sync::Arc;
    icon::install_desktop_entry();
    let cfg_path = config::config_path();
    let cfg = config::load_config(&cfg_path)?;
    let metrics = Arc::new(metrics::Metrics::open(&metrics::default_dir())?);
    let handle = watcher::Handle::new();
    handle.update_config(cfg.clone());
    // Debug speech never outlives a restart.
    let debug_file = sync::debug_speech_path();
    sync::set_debug_speech(&debug_file, false);

    // The watcher owns thread-bound things (audio device), so it's built on its own thread.
    let (wcfg, wmetrics, whandle) = (cfg.clone(), metrics.clone(), handle.clone());
    let input = activity::start();
    let watcher_thread = std::thread::spawn(move || -> anyhow::Result<()> {
        let start = Instant::now();
        let deps = watcher::Deps {
            camera: Box::new(watcher::RealCamera::new(&wcfg.camera_name)),
            analyser: Box::new(face::OnnxAnalyser::new()?),
            alarm: Box::new(alarm::Alarm::default()),
            sound: Box::new(audio::RodioSound::new(wcfg.keepalive_amplitude, &wcfg.audio_device)?),
            inhibit: inhibit::system_inhibitor(),
            metrics: wmetrics,
            clock: Box::new(move || start.elapsed().as_secs_f64()),
            wall: Box::new(|| chrono::Local::now().naive_local()),
            sleep: Box::new(std::thread::sleep),
            input_recent: Box::new(move || input.load(std::sync::atomic::Ordering::Relaxed)),
        };
        watcher::Watcher::new(wcfg, deps, whandle).run_forever();
        Ok(())
    });

    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async {
        use ksni::TrayMethods;
        let tray = tray::BuddyTray { handle: handle.clone(), status: handle.status() };
        let tray_handle = match tray.spawn().await {
            Ok(h) => Some(h),
            Err(e) => {
                eprintln!("tray: {e}");
                None
            }
        };
        // Until Quit: keep the tray and status file fresh, pick up saved settings.
        let status_file = sync::status_path();
        let live_file = sync::live_path();
        let mut config_watch = sync::ConfigWatcher::new(&cfg_path);
        let mut pause_watch = sync::PauseWatcher::new();
        let mut last_written = (None, Instant::now());
        while !watcher_thread.is_finished() {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let s = handle.status();
            if let Some(t) = &tray_handle {
                t.update(|tr| tr.status = s).await;
            }
            if last_written.0 != Some(s) || last_written.1.elapsed() > Duration::from_secs(30) {
                sync::write_status(&status_file, s);
                last_written = (Some(s), Instant::now());
            }
            if let Some(l) = handle.take_live() {
                sync::write_live(&live_file, &l);
            }
            if let Some(c) = config_watch.changed() {
                handle.update_config(c);
            }
            handle.set_speak_tracking(sync::debug_speech_on(&debug_file));
            match pause_watch.changed(std::time::SystemTime::now()) {
                Some(d) if d.is_zero() => handle.resume(),
                Some(d) => handle.pause(d),
                None => {}
            }
        }
        let _ = std::fs::remove_file(&status_file);
        anyhow::Ok(())
    })?;
    watcher_thread.join().map_err(|_| anyhow::anyhow!("watcher thread panicked"))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn version_flag_prints_the_version() {
        use clap::CommandFactory;
        assert_eq!(Cli::command().get_version(), Some(env!("CARGO_PKG_VERSION")));
        let e = Cli::try_parse_from(["wake-up-buddy", "--version"]).err().expect("--version exits");
        assert_eq!(e.kind(), clap::error::ErrorKind::DisplayVersion);
    }
}
