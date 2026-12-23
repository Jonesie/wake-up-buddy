//! Spoken prompts: natural Piper voices when available, else the system
//! robot voice (speech-dispatcher). Piper voices are downloaded on demand
//! and each phrase is cached as a WAV, so repeats (the countdown) are instant.

use std::path::{Path, PathBuf};
use std::process::Command;

pub struct Voice {
    pub id: &'static str,
    pub label: &'static str,
    /// Path under rhasspy/piper-voices, without the extension.
    hf: &'static str,
}

/// The built-in robot voice: always there, no download.
pub const ROBOT: &str = "";
pub const ROBOT_LABEL: &str = "Robot (built in)";

pub const VOICES: &[Voice] = &[
    Voice { id: "en_GB-alba-medium", label: "Alba (Scottish, female)", hf: "en/en_GB/alba/medium/en_GB-alba-medium" },
    Voice { id: "en_GB-alan-medium", label: "Alan (Scottish, male)", hf: "en/en_GB/alan/medium/en_GB-alan-medium" },
    Voice { id: "en_GB-jenny_dioco-medium", label: "Jenny (English, female)", hf: "en/en_GB/jenny_dioco/medium/en_GB-jenny_dioco-medium" },
    Voice { id: "en_GB-northern_english_male-medium", label: "Northern English (male)", hf: "en/en_GB/northern_english_male/medium/en_GB-northern_english_male-medium" },
    Voice { id: "en_GB-cori-high", label: "Cori (English, female)", hf: "en/en_GB/cori/high/en_GB-cori-high" },
    Voice { id: "en_US-lessac-medium", label: "Lessac (American, female)", hf: "en/en_US/lessac/medium/en_US-lessac-medium" },
    Voice { id: "en_US-amy-medium", label: "Amy (American, female)", hf: "en/en_US/amy/medium/en_US-amy-medium" },
    Voice { id: "en_US-ryan-medium", label: "Ryan (American, male)", hf: "en/en_US/ryan/medium/en_US-ryan-medium" },
];

pub fn label(id: &str) -> &'static str {
    VOICES.iter().find(|v| v.id == id).map(|v| v.label).unwrap_or(ROBOT_LABEL)
}

pub fn voices_dir() -> PathBuf {
    dirs::data_local_dir().unwrap_or_else(|| PathBuf::from(".")).join("wake-up-buddy/voices")
}

fn cache_dir() -> PathBuf {
    dirs::cache_dir().unwrap_or_else(|| PathBuf::from("/tmp")).join("wake-up-buddy/speech")
}

fn model_path(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.onnx"))
}

pub fn is_downloaded(id: &str) -> bool {
    let d = voices_dir();
    model_path(&d, id).exists() && d.join(format!("{id}.onnx.json")).exists()
}

/// The `piper` program, if installed (on PATH or in ~/.local/bin).
pub fn piper() -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if let Some(h) = dirs::home_dir() {
        dirs.push(h.join(".local/bin"));
    }
    dirs.into_iter().map(|d| d.join("piper")).find(|p| p.is_file())
}

/// Download a voice (about 60 MB). Blocking.
pub fn download(id: &str) -> anyhow::Result<()> {
    let v = VOICES.iter().find(|v| v.id == id).ok_or_else(|| anyhow::anyhow!("unknown voice {id}"))?;
    let dir = voices_dir();
    std::fs::create_dir_all(&dir)?;
    // The small config last, so a half-finished download isn't "downloaded".
    for ext in ["onnx", "onnx.json"] {
        let url = format!("https://huggingface.co/rhasspy/piper-voices/resolve/main/{}.{ext}", v.hf);
        let dest = dir.join(format!("{id}.{ext}"));
        let part = dir.join(format!("{id}.{ext}.part"));
        let ok = Command::new("curl").args(["-sSfL", "-o"]).arg(&part).arg(&url).status()?.success();
        if !ok {
            let _ = std::fs::remove_file(&part);
            anyhow::bail!("couldn't download {url}");
        }
        std::fs::rename(&part, &dest)?;
    }
    Ok(())
}

#[derive(Debug, PartialEq)]
enum Engine {
    Piper,
    Robot,
}

fn engine(voice: &str, have_piper: bool, downloaded: bool) -> Engine {
    if voice != ROBOT && have_piper && downloaded { Engine::Piper } else { Engine::Robot }
}

/// Where a phrase in a voice is cached: same voice and text, same file.
fn cache_file(dir: &Path, voice: &str, text: &str) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    dir.join(format!("{voice}-{:016x}.wav", h.finish()))
}

/// Render a phrase with Piper (or reuse the cached file).
fn render(piper: &Path, voice: &str, text: &str) -> anyhow::Result<PathBuf> {
    let dir = cache_dir();
    let out = cache_file(&dir, voice, text);
    if out.exists() {
        return Ok(out);
    }
    std::fs::create_dir_all(&dir)?;
    let tmp = out.with_extension("part.wav");
    let mut child = Command::new(piper)
        .arg("-m")
        .arg(model_path(&voices_dir(), voice))
        .arg("-f")
        .arg(&tmp)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    {
        use std::io::Write;
        let mut stdin = child.stdin.take().expect("piped");
        stdin.write_all(text.as_bytes())?;
    }
    if !child.wait()?.success() || !tmp.exists() {
        anyhow::bail!("piper failed");
    }
    std::fs::rename(&tmp, &out)?;
    Ok(out)
}

/// Download the voice if it's a natural one that isn't here yet.
fn ensure(voice: &str) {
    if voice != ROBOT && piper().is_some() && !is_downloaded(voice) {
        let _ = download(voice);
    }
}

/// Our own stream name and full volume: PipeWire remembers a volume per app
/// name, and "paplay" may have been turned right down by something else.
fn player_args(device: &str) -> Vec<String> {
    let mut a = vec!["--volume=65536".to_string(), "--property=application.name=Wake Up Buddy voice".to_string()];
    if !device.is_empty() {
        a.push(format!("--device={device}"));
    }
    a
}

/// Speak and wait until it's said. `device` is a sound output ("" = default).
/// A natural voice that isn't downloaded yet is fetched first.
pub fn say(voice: &str, device: &str, text: &str) {
    ensure(voice);
    if let Some(p) = piper().filter(|_| engine(voice, true, is_downloaded(voice)) == Engine::Piper)
        && let Ok(wav) = render(&p, voice, text)
    {
        let mut c = Command::new("paplay");
        c.args(player_args(device));
        if c.arg(&wav).status().map(|s| s.success()).unwrap_or(false) {
            return;
        }
    }
    let _ = Command::new("spd-say").args(["-w", "-r", "-10", text]).status();
}

/// Render phrases ahead of time so they play without a delay.
pub fn prepare(voice: &str, texts: &[&str]) {
    ensure(voice);
    if let Some(p) = piper().filter(|_| engine(voice, true, is_downloaded(voice)) == Engine::Piper) {
        for t in texts {
            let _ = render(&p, voice, t);
        }
    }
}

/// Speaks on its own thread, so the caller never waits. If several
/// messages pile up, only the newest is said.
pub struct Announcer(std::sync::mpsc::Sender<(String, String, String)>);

impl Announcer {
    pub fn new() -> Self {
        let (tx, rx) = std::sync::mpsc::channel::<(String, String, String)>();
        std::thread::spawn(move || {
            while let Ok(mut m) = rx.recv() {
                while let Ok(newer) = rx.try_recv() {
                    m = newer;
                }
                say(&m.0, &m.1, &m.2);
            }
        });
        Self(tx)
    }
    pub fn say(&self, voice: &str, device: &str, text: &str) {
        let _ = self.0.send((voice.into(), device.into(), text.into()));
    }
}

impl Default for Announcer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_ids_are_unique_and_labelled() {
        let mut ids: Vec<_> = VOICES.iter().map(|v| v.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), VOICES.len());
        assert!(VOICES.iter().all(|v| v.hf.ends_with(v.id)));
        assert_eq!(label("en_GB-alba-medium"), "Alba (Scottish, female)");
        assert_eq!(label(""), ROBOT_LABEL);
        assert_eq!(label("gone-voice"), ROBOT_LABEL);
    }

    #[test]
    fn falls_back_to_the_robot_unless_piper_and_the_voice_are_there() {
        assert_eq!(engine("en_GB-alba-medium", true, true), Engine::Piper);
        assert_eq!(engine("en_GB-alba-medium", false, true), Engine::Robot);
        assert_eq!(engine("en_GB-alba-medium", true, false), Engine::Robot);
        assert_eq!(engine(ROBOT, true, true), Engine::Robot);
    }

    #[test]
    fn plays_at_full_volume_under_its_own_name() {
        let a = player_args("");
        assert!(a.contains(&"--volume=65536".to_string()));
        assert!(a.iter().any(|x| x == "--property=application.name=Wake Up Buddy voice"));
        assert!(!a.iter().any(|x| x.starts_with("--device")));
        assert!(player_args("hdmi").contains(&"--device=hdmi".to_string()));
    }

    #[test]
    fn each_phrase_and_voice_has_its_own_cache_file() {
        let d = Path::new("/c");
        assert_eq!(cache_file(d, "a", "Five"), cache_file(d, "a", "Five"));
        assert_ne!(cache_file(d, "a", "Five"), cache_file(d, "a", "Four"));
        assert_ne!(cache_file(d, "a", "Five"), cache_file(d, "b", "Five"));
    }
}
