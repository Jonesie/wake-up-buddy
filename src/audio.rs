#![allow(clippy::excessive_precision)] // Paul Kellet's published filter constants
//! Sound: the alarm and the near-silent soundbar keep-alive.

use crate::config::AlarmSound;
use std::f32::consts::TAU;
use std::num::NonZero;
use std::time::Duration;

pub const MOTHER_1: &[u8] = include_bytes!("../assets/mother-1.wav");
pub const MOTHER_2: &[u8] = include_bytes!("../assets/mother-2.wav");

/// A 16-bit mono PCM WAV: (sample rate, samples in -1..1).
pub fn parse_wav(b: &[u8]) -> Option<(u32, Vec<f32>)> {
    if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return None;
    }
    let (mut i, mut rate, mut ok) = (12usize, 0u32, false);
    while i + 8 <= b.len() {
        let id = &b[i..i + 4];
        let len = u32::from_le_bytes(b[i + 4..i + 8].try_into().ok()?) as usize;
        let body = b.get(i + 8..(i + 8 + len).min(b.len()))?;
        if id == b"fmt " && body.len() >= 16 {
            let fmt = u16::from_le_bytes([body[0], body[1]]);
            let ch = u16::from_le_bytes([body[2], body[3]]);
            rate = u32::from_le_bytes(body[4..8].try_into().ok()?);
            let bits = u16::from_le_bytes([body[14], body[15]]);
            ok = fmt == 1 && ch == 1 && bits == 16;
        } else if id == b"data" && ok {
            let v = body.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect();
            return Some((rate, v));
        }
        i += 8 + len + (len & 1);
    }
    None
}

/// Linear-interpolation resample to `to` Hz, normalised to peak `gain`.
fn resample(from: u32, v: &[f32], to: u32, gain: f32) -> Vec<f32> {
    let n = (v.len() as u64 * to as u64 / from as u64) as usize;
    let p = v.iter().fold(0.0f32, |m, x| m.max(x.abs())).max(1e-6);
    (0..n)
        .map(|i| {
            let x = i as f32 * from as f32 / to as f32;
            let (j, f) = (x as usize, x.fract());
            let a = v[j.min(v.len() - 1)];
            let b = v[(j + 1).min(v.len() - 1)];
            (a + (b - a) * f) * gain / p
        })
        .collect()
}

fn silence(rate: u32, secs: f32) -> Vec<f32> {
    vec![0.0; (rate as f32 * secs) as usize]
}

/// Civil-defence wail: 8 s, pitch rising 350→950 Hz then falling back.
fn siren(rate: u32) -> Vec<f32> {
    let r = rate as f32;
    let mut ph = 0.0f32;
    (0..(8.0 * r) as usize)
        .map(|i| {
            let t = i as f32 / r;
            let shape = (std::f32::consts::PI * t / 8.0).sin().powi(2);
            ph = (ph + TAU * (350.0 + 600.0 * shape) / r) % TAU;
            0.95 * (0.8 * ph.sin() - 0.2 * (3.0 * ph).sin())
        })
        .collect()
}

/// One 3 s Cat's Paw cycle: two soft paw taps and a light bell.
fn cat_paw_cycle(rate: u32, gain: f32, seed: &mut u64) -> Vec<f32> {
    let r = rate as f32;
    let mut v = vec![0.0f32; (3.0 * r) as usize];
    for start in [0.0f32, 0.22] {
        let s0 = (start * r) as usize;
        for k in 0..(0.09 * r) as usize {
            let t = k as f32 / r;
            *seed ^= *seed << 13;
            *seed ^= *seed >> 7;
            *seed ^= *seed << 17;
            let w = (*seed >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0;
            v[s0 + k] += 0.3 * (TAU * 160.0 * t).sin() * (-t / 0.025).exp() + 0.08 * w * (-t / 0.01).exp();
        }
    }
    let b0 = (0.6 * r) as usize;
    for k in 0..(2.2 * r) as usize {
        let t = k as f32 / r;
        v[b0 + k] += 0.25 * ((TAU * 1320.0 * t).sin() + 0.3 * (TAU * 2640.0 * t).sin()) / 1.3 * (-t / 0.6).exp();
    }
    v.iter_mut().for_each(|x| *x *= gain);
    v
}

/// The alarm as an intro (played once) and a loop (repeated until stopped).
pub fn alarm_parts(kind: AlarmSound, rate: u32) -> (Vec<f32>, Vec<f32>) {
    match kind {
        AlarmSound::Nuclear => (alarm_samples(rate, 2.0, 0.0), siren(rate)),
        AlarmSound::CatPaw => {
            let mut seed = 0x9E37_79B9_7F4A_7C15u64;
            let intro = (0..10).flat_map(|i| cat_paw_cycle(rate, 0.3 + 0.06 * i as f32, &mut seed)).collect();
            (intro, cat_paw_cycle(rate, 1.0, &mut seed))
        }
        AlarmSound::Mother => {
            let (r1, c1) = parse_wav(MOTHER_1).expect("embedded clip");
            let (r2, c2) = parse_wav(MOTHER_2).expect("embedded clip");
            let mut intro = resample(r1, &c1, rate, 0.45);
            intro.extend(silence(rate, 1.2));
            intro.extend(resample(r2, &c2, rate, 0.65));
            intro.extend(silence(rate, 1.2));
            let mut lp = resample(r2, &c2, rate, 0.95);
            lp.extend(silence(rate, 1.3));
            lp.extend(resample(r1, &c1, rate, 0.95));
            lp.extend(silence(rate, 1.3));
            (intro, lp)
        }
    }
}

/// Alarm: a soft 440 Hz tone rising from silence to 0.3 over `lead_in_s` (so a
/// soundbar waking from standby doesn't swallow the loud part), then a loud
/// square-wave buzzer alternating 880/660 Hz every 0.25 s.
pub fn alarm_samples(rate: u32, lead_in_s: f32, buzz_s: f32) -> Vec<f32> {
    let r = rate as f32;
    let lead = (lead_in_s * r) as usize;
    let buzz = (buzz_s * r) as usize;
    let mut v = Vec::with_capacity(lead + buzz);
    for i in 0..lead {
        let t = i as f32 / r;
        v.push(0.3 * (t / lead_in_s) * (std::f32::consts::TAU * 440.0 * t).sin());
    }
    for i in 0..buzz {
        let t = i as f32 / r;
        let f = if ((t / 0.25) as u32).is_multiple_of(2) { 880.0 } else { 660.0 };
        v.push(if (t * f).fract() < 0.5 { 0.9 } else { -0.9 });
    }
    v
}

/// Endless mono pink noise (Paul Kellet's filter) scaled to `amplitude`.
pub struct PinkNoise {
    rate: u32,
    amplitude: f32,
    b: [f32; 7],
    seed: u64,
}

pub fn pink_noise(rate: u32, amplitude: f32) -> PinkNoise {
    PinkNoise { rate, amplitude, b: [0.0; 7], seed: 0x2545_F491_4F6C_DD1D }
}

impl Iterator for PinkNoise {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        // xorshift white noise in -1..1
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        let w = (self.seed >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0;
        let b = &mut self.b;
        b[0] = 0.99886 * b[0] + w * 0.0555179;
        b[1] = 0.99332 * b[1] + w * 0.0750759;
        b[2] = 0.96900 * b[2] + w * 0.153_852;
        b[3] = 0.86650 * b[3] + w * 0.3104856;
        b[4] = 0.55000 * b[4] + w * 0.5329522;
        b[5] = -0.7616 * b[5] - w * 0.0168980;
        let pink = b[0] + b[1] + b[2] + b[3] + b[4] + b[5] + b[6] + w * 0.5362;
        b[6] = w * 0.115926;
        // the filter output peaks around ±1 after scaling by 0.11
        Some(self.amplitude * (pink * 0.11).clamp(-3.0, 3.0))
    }
}

impl rodio::Source for PinkNoise {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> rodio::ChannelCount {
        NonZero::new(1).expect("1 is non-zero")
    }
    fn sample_rate(&self) -> rodio::SampleRate {
        NonZero::new(self.rate).expect("rate is non-zero")
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

/// Sound outputs (PipeWire sinks) as (name, description), from `pactl -f json list sinks`.
pub fn parse_sinks(json: &str) -> Vec<(String, String)> {
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| Some((s["name"].as_str()?.to_string(), s["description"].as_str().unwrap_or("").to_string())))
        .collect()
}

/// Our playback streams: those whose client belongs to process `pid`.
fn our_streams(clients: &str, inputs: &str, pid: u32) -> Vec<u64> {
    let parse = |j: &str| serde_json::from_str::<serde_json::Value>(j).unwrap_or_default();
    let pid = pid.to_string();
    let ours: Vec<u64> = parse(clients)
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["properties"]["application.process.id"].as_str() == Some(pid.as_str()))
        .filter_map(|c| num(&c["index"]))
        .collect();
    parse(inputs)
        .as_array()
        .into_iter()
        .flatten()
        // pactl gives the client as a string ("531"), the index as a number.
        .filter(|i| num(&i["client"]).is_some_and(|c| ours.contains(&c)))
        .filter_map(|i| num(&i["index"]))
        .collect()
}

fn num(v: &serde_json::Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str()?.parse().ok())
}

fn pactl(args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("pactl").args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).to_string())
}

/// The sound outputs on this computer.
pub fn list_outputs() -> Vec<(String, String)> {
    pactl(&["-f", "json", "list", "sinks"]).map(|j| parse_sinks(&j)).unwrap_or_default()
}

/// Send this process's sound to `device` (a sink name; empty = the system
/// default). Runs in the background: the stream can take a moment to appear.
pub fn route_to(device: &str) {
    let device = device.trim().to_string();
    std::thread::spawn(move || {
        let target = if device.is_empty() { pactl(&["get-default-sink"]).map(|s| s.trim().to_string()) } else { Some(device) };
        let Some(target) = target else { return };
        for _ in 0..20 {
            let (Some(c), Some(i)) = (pactl(&["-f", "json", "list", "clients"]), pactl(&["-f", "json", "list", "sink-inputs"])) else { return };
            let streams = our_streams(&c, &i, std::process::id());
            if std::env::var_os("WUB_DEBUG").is_some() {
                eprintln!("debug: sound streams {streams:?} -> {target}");
            }
            if !streams.is_empty() {
                for s in streams {
                    if pactl(&["move-sink-input", &s.to_string(), &target]).is_none() {
                        eprintln!("sound: can't move to {target}");
                    }
                }
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
}

/// Everything the watcher needs from the speakers. All methods are idempotent.
/// A camera shutter: two short clicks (open, close) about 80 ms apart.
pub fn shutter_samples(rate: u32) -> Vec<f32> {
    let n = (rate as f32 * 0.16) as usize;
    let mut v = vec![0.0f32; n];
    let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
    for (start, gain) in [(0.0f32, 0.8f32), (0.08, 0.6)] {
        let s0 = (start * rate as f32) as usize;
        for i in 0..(rate as f32 * 0.03) as usize {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let w = (seed >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0;
            let t = i as f32 / rate as f32;
            let thunk = (TAU * 180.0 * t).sin() * 0.5;
            if let Some(x) = v.get_mut(s0 + i) {
                *x += gain * (w + thunk) * (-t / 0.004).exp();
            }
        }
    }
    v.iter_mut().for_each(|x| *x = x.clamp(-1.0, 1.0));
    v
}

pub trait Sound {
    fn start_keepalive(&mut self);
    fn stop_keepalive(&mut self);
    fn start_alarm(&mut self, kind: AlarmSound);
    fn stop_alarm(&mut self);
    /// Use this output (sink name; empty = system default).
    fn set_device(&mut self, _device: &str) {}
    /// Camera click, when a photo is kept.
    fn shutter(&mut self) {}
    /// Say something without waiting (debug announcements).
    fn announce(&mut self, _voice: &str, _text: &str) {}
}

const RATE: u32 = 48000;

/// Real speakers via rodio (PipeWire/ALSA default output).
/// Not `Send`: create it on the thread that uses it.
pub struct RodioSound {
    handle: rodio::MixerDeviceSink,
    amplitude: f32,
    keepalive: Option<rodio::Player>,
    alarm: Option<rodio::Player>,
    shutter: Option<rodio::Player>,
    device: String,
    announcer: Option<crate::speech::Announcer>,
}

impl RodioSound {
    pub fn new(keepalive_amplitude: f32, device: &str) -> anyhow::Result<Self> {
        let mut handle = rodio::DeviceSinkBuilder::open_default_sink()?;
        handle.log_on_drop(false);
        // Always route, even to the default: PipeWire remembers the last
        // output per app and would otherwise reuse it.
        route_to(device);
        Ok(Self { handle, amplitude: keepalive_amplitude, keepalive: None, alarm: None, shutter: None, device: device.into(), announcer: None })
    }
}

impl Sound for RodioSound {
    fn start_keepalive(&mut self) {
        if self.keepalive.is_none() {
            let p = rodio::Player::connect_new(self.handle.mixer());
            p.append(pink_noise(RATE, self.amplitude));
            self.keepalive = Some(p);
        }
    }
    fn stop_keepalive(&mut self) {
        if let Some(p) = self.keepalive.take() {
            p.stop();
        }
    }
    fn start_alarm(&mut self, kind: AlarmSound) {
        if self.alarm.is_none() {
            use rodio::Source;
            let p = rodio::Player::connect_new(self.handle.mixer());
            let (intro, lp) = alarm_parts(kind, RATE);
            let buf = |v| rodio::buffer::SamplesBuffer::new(NonZero::new(1).unwrap(), NonZero::new(RATE).unwrap(), v);
            p.append(buf(intro));
            p.append(buf(lp).repeat_infinite());
            self.alarm = Some(p);
        }
    }
    fn stop_alarm(&mut self) {
        if let Some(p) = self.alarm.take() {
            p.stop();
        }
    }
    fn set_device(&mut self, device: &str) {
        self.device = device.into();
        route_to(device);
    }
    fn shutter(&mut self) {
        let p = rodio::Player::connect_new(self.handle.mixer());
        p.append(rodio::buffer::SamplesBuffer::new(NonZero::new(1).unwrap(), NonZero::new(RATE).unwrap(), shutter_samples(RATE)));
        self.shutter = Some(p); // kept until the next one, so it plays out
    }
    fn announce(&mut self, voice: &str, text: &str) {
        self.announcer.get_or_insert_with(crate::speech::Announcer::new).say(voice, &self.device, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alarm_has_quiet_lead_in_then_loud() {
        let s = alarm_samples(48000, 2.0, 3.0);
        assert_eq!(s.len(), 48000 * 5);
        let peak = |v: &[f32]| v.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(peak(&s[..96000]) <= 0.31, "lead-in peak {}", peak(&s[..96000]));
        assert!(peak(&s[96000..]) >= 0.89);
        assert!(peak(&s[..4800]) < 0.05, "lead-in starts near silent");
    }

    #[test]
    fn pink_noise_peak_within_amplitude() {
        let v: Vec<f32> = pink_noise(48000, 0.001).take(48000).collect();
        let peak = v.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        let rms = (v.iter().map(|x| x * x).sum::<f32>() / v.len() as f32).sqrt();
        assert!(peak <= 0.004, "peak {peak}");
        assert!(rms > 0.0);
    }

    fn peak(v: &[f32]) -> f32 {
        v.iter().fold(0.0f32, |m, x| m.max(x.abs()))
    }

    fn crossings(v: &[f32]) -> usize {
        v.windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count()
    }

    #[test]
    fn nuclear_siren_soft_start_then_loud_wail() {
        let (intro, lp) = alarm_parts(AlarmSound::Nuclear, 48000);
        assert!(peak(&intro[..24000]) < 0.2, "soft start");
        assert!(peak(&lp) > 0.8, "loud");
        // pitch rises through the first half of the wail
        assert!(crossings(&lp[..48000]) < crossings(&lp[3 * 48000..4 * 48000]));
    }

    #[test]
    fn cat_paw_is_gentle_and_grows() {
        let (intro, lp) = alarm_parts(AlarmSound::CatPaw, 48000);
        assert!(peak(&intro).max(peak(&lp)) <= 0.45, "gentle");
        assert!(peak(&lp) > 0.2, "audible");
        assert!(peak(&intro[..3 * 48000]) < 0.7 * peak(&lp), "starts quieter");
    }

    #[test]
    fn mother_says_wake_up_lazy_head() {
        let (rate, clip) = parse_wav(MOTHER_1).unwrap();
        assert_eq!(rate, 22050);
        assert!(clip.len() > 22050, "over a second of speech");
        let (intro, lp) = alarm_parts(AlarmSound::Mother, 48000);
        assert!(peak(&lp) > 0.5 && peak(&lp) <= 1.0);
        assert!(peak(&intro) < peak(&lp));
    }

    #[test]
    fn lists_sinks_by_name_and_description() {
        let j = r#"[{"index":161,"name":"alsa_output.iec958-stereo","description":"Built-in Audio Digital Stereo (IEC958)"},
                    {"index":619,"name":"alsa_output.hdmi-stereo","description":"HDMI"}]"#;
        assert_eq!(parse_sinks(j), vec![
            ("alsa_output.iec958-stereo".to_string(), "Built-in Audio Digital Stereo (IEC958)".to_string()),
            ("alsa_output.hdmi-stereo".to_string(), "HDMI".to_string()),
        ]);
        assert!(parse_sinks("not json").is_empty());
    }

    #[test]
    fn finds_only_this_processes_streams() {
        let clients = r#"[{"index":531,"properties":{"application.process.id":"42"}},
                          {"index":309,"properties":{"application.process.id":"7"}}]"#;
        let inputs = r#"[{"index":532,"client":"531"},{"index":310,"client":"309"},{"index":600,"client":531}]"#;
        assert_eq!(our_streams(clients, inputs, 42), vec![532, 600]);
        assert!(our_streams(clients, inputs, 99).is_empty());
    }

    #[test]
    fn parse_wav_rejects_junk() {
        assert!(parse_wav(b"not a wav file at all, sorry").is_none());
    }

    #[test]
    fn shutter_is_two_short_clicks() {
        let v = shutter_samples(48000);
        assert!(v.len() < 48000 / 4, "short");
        assert!(peak(&v[..1000]) > 0.3, "first click");
        assert!(peak(&v[2400..3600]) < 0.01, "quiet between");
        assert!(peak(&v[3840..5000]) > 0.2, "second click");
        assert!(peak(&v) <= 1.0);
    }

    #[test]
    fn pink_noise_has_no_dc_offset() {
        let v: Vec<f32> = pink_noise(48000, 1.0).take(480000).collect();
        let mean = v.iter().sum::<f32>() / v.len() as f32;
        assert!(mean.abs() < 0.02, "mean {mean}");
    }
}
