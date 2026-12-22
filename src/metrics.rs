//! Metrics as plain CSV files: monthly checks, alarms, events.

use crate::alarm::Dismissed;
use crate::detector::{Trigger, Verdict};
use chrono::{Datelike, NaiveDate, NaiveDateTime, Timelike};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const TS: &str = "%Y-%m-%d %H:%M:%S";

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Summary {
    pub checks: u32,
    pub present_minutes: f32,
    pub suspicious: u32,
    pub alarms: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AlarmRow {
    pub ts: String,
    pub trigger: String,
    pub dismissed: String,
    pub seconds_to_wake: f32,
    pub photo: Option<String>,
}

pub struct Metrics {
    dir: PathBuf,
    lock: Mutex<()>,
}

pub fn default_dir() -> PathBuf {
    dirs::state_dir().unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".local/state")).join("wake-up-buddy")
}

fn verdict_str(v: Verdict) -> &'static str {
    match v {
        Verdict::Away => "away",
        Verdict::Awake => "awake",
        Verdict::Suspicious => "suspicious",
        Verdict::Doubtful => "doubtful",
    }
}

fn trigger_str(t: Trigger) -> &'static str {
    match t {
        Trigger::Eyes => "eyes",
        Trigger::Head => "head",
        Trigger::FaceLost => "face_lost",
    }
}

fn opt(v: Option<f32>) -> String {
    v.map(|x| format!("{x:.4}")).unwrap_or_default()
}

impl Metrics {
    pub fn open(dir: &Path) -> anyhow::Result<Self> {
        std::fs::create_dir_all(dir)?;
        Ok(Self { dir: dir.to_path_buf(), lock: Mutex::new(()) })
    }

    fn checks_file(&self, d: NaiveDate) -> PathBuf {
        self.dir.join(format!("checks-{:04}-{:02}.csv", d.year(), d.month()))
    }

    fn append(&self, file: &Path, header: &str, row: &[String]) {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let new = !file.exists();
        let res = (|| -> anyhow::Result<()> {
            let f = std::fs::OpenOptions::new().create(true).append(true).open(file)?;
            let mut w = csv::WriterBuilder::new().has_headers(false).from_writer(f);
            if new {
                w.write_record(header.split(','))?;
            }
            w.write_record(row)?;
            w.flush()?;
            Ok(())
        })();
        if let Err(e) = res {
            eprintln!("metrics: can't write {}: {e}", file.display());
        }
    }

    fn read(&self, file: &Path) -> Vec<csv::StringRecord> {
        let Ok(mut r) = csv::ReaderBuilder::new().flexible(true).from_path(file) else { return vec![] };
        r.records().flatten().collect()
    }

    pub fn record_check(&self, ts: NaiveDateTime, v: Verdict, ear: Option<f32>, pitch: Option<f32>, interval_s: f32) {
        let row = [ts.format(TS).to_string(), verdict_str(v).into(), opt(ear), opt(pitch), format!("{interval_s}")];
        self.append(&self.checks_file(ts.date()), "ts,verdict,ear,pitch,interval_s", &row);
    }

    /// Written once, after the alarm has been dismissed.
    pub fn record_alarm(&self, ts: NaiveDateTime, t: Trigger, d: &Dismissed, seconds_to_wake: f32, photo: Option<&str>) {
        let row = [ts.format(TS).to_string(), trigger_str(t).into(), d.as_str().into(), format!("{seconds_to_wake:.1}"), photo.unwrap_or("").into()];
        self.append(&self.dir.join("alarms.csv"), "ts,trigger,dismissed,seconds_to_wake,photo", &row);
    }

    pub fn record_event(&self, ts: NaiveDateTime, kind: &str, detail: &str) {
        let row = [ts.format(TS).to_string(), kind.into(), detail.into()];
        self.append(&self.dir.join("events.csv"), "ts,kind,detail", &row);
    }

    fn alarm_rows(&self) -> Vec<(NaiveDateTime, AlarmRow)> {
        self.read(&self.dir.join("alarms.csv"))
            .into_iter()
            .filter(|r| r.len() >= 5)
            .filter_map(|r| {
                let ts = NaiveDateTime::parse_from_str(&r[0], TS).ok()?;
                let row = AlarmRow {
                    ts: r[0].to_string(),
                    trigger: r[1].to_string(),
                    dismissed: r[2].to_string(),
                    seconds_to_wake: r[3].parse().ok()?,
                    photo: Some(r[4].to_string()).filter(|p| !p.is_empty()),
                };
                Some((ts, row))
            })
            .collect()
    }

    pub fn today_summary(&self, day: NaiveDate) -> Summary {
        let mut s = Summary { checks: 0, present_minutes: 0.0, suspicious: 0, alarms: 0 };
        for r in self.read(&self.checks_file(day)) {
            if r.len() < 5 || NaiveDateTime::parse_from_str(&r[0], TS).map(|t| t.date()) != Ok(day) {
                continue;
            }
            s.checks += 1;
            if &r[1] != "away" {
                s.present_minutes += r[4].parse::<f32>().unwrap_or(0.0) / 60.0;
            }
            if &r[1] == "suspicious" {
                s.suspicious += 1;
            }
        }
        s.alarms = self.alarm_rows().iter().filter(|(t, _)| t.date() == day).count() as u32;
        s
    }

    pub fn alarms_by_hour(&self, since: NaiveDate) -> [u32; 24] {
        let mut b = [0u32; 24];
        for (t, _) in self.alarm_rows() {
            if t.date() >= since {
                b[t.hour() as usize] += 1;
            }
        }
        b
    }

    pub fn recent_alarms(&self, limit: usize) -> Vec<AlarmRow> {
        let mut rows = self.alarm_rows();
        rows.sort_by_key(|r| std::cmp::Reverse(r.0));
        rows.into_iter().take(limit).map(|(_, r)| r).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alarm::Dismissed;
    use crate::detector::{Trigger, Verdict};
    use chrono::{NaiveDate, NaiveDateTime};

    fn at(d: u32, h: u32, m: u32, s: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, d).unwrap().and_hms_opt(h, m, s).unwrap()
    }

    #[test]
    fn today_summary_counts() {
        let dir = tempfile::tempdir().unwrap();
        let m = Metrics::open(dir.path()).unwrap();
        for (i, v) in [Verdict::Awake, Verdict::Awake, Verdict::Away, Verdict::Awake, Verdict::Suspicious].iter().enumerate() {
            m.record_check(at(22, 10, 0, i as u32 * 30 % 60), *v, Some(0.3), Some(-5.0), 30.0);
        }
        m.record_check(at(21, 10, 0, 0), Verdict::Awake, Some(0.3), Some(0.0), 30.0); // other day
        m.record_alarm(at(22, 13, 10, 0), Trigger::Eyes, &Dismissed::Awake, 4.0, None);
        let s = m.today_summary(NaiveDate::from_ymd_opt(2026, 12, 22).unwrap());
        assert_eq!(s, Summary { checks: 5, present_minutes: 2.0, suspicious: 1, alarms: 1 });
    }

    #[test]
    fn alarms_by_hour_buckets() {
        let dir = tempfile::tempdir().unwrap();
        let m = Metrics::open(dir.path()).unwrap();
        for (h, mi) in [(13, 10), (13, 50), (9, 0)] {
            m.record_alarm(at(22, h, mi, 0), Trigger::Eyes, &Dismissed::Awake, 3.0, None);
        }
        m.record_alarm(at(1, 13, 0, 0), Trigger::Eyes, &Dismissed::Awake, 3.0, None); // before `since`
        let b = m.alarms_by_hour(NaiveDate::from_ymd_opt(2026, 12, 10).unwrap());
        assert_eq!((b[13], b[9], b.iter().sum::<u32>()), (2, 1, 3));
    }

    #[test]
    fn recent_alarms_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let m = Metrics::open(dir.path()).unwrap();
        m.record_alarm(at(22, 9, 0, 0), Trigger::Head, &Dismissed::Timeout, 60.0, None);
        m.record_alarm(at(22, 13, 0, 0), Trigger::Eyes, &Dismissed::Input, 7.5, Some("2026-12-22_130000.jpg"));
        let r = m.recent_alarms(10);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].ts, "2026-12-22 13:00:00");
        assert_eq!(r[0].trigger, "eyes");
        assert_eq!(r[0].dismissed, "click");
        assert_eq!(r[0].photo.as_deref(), Some("2026-12-22_130000.jpg"));
        assert_eq!(r[1].photo, None);
        assert_eq!(m.recent_alarms(1).len(), 1);
    }

    #[test]
    fn csv_files_have_headers_and_month_split() {
        let dir = tempfile::tempdir().unwrap();
        let m = Metrics::open(dir.path()).unwrap();
        m.record_check(at(31, 23, 59, 30), Verdict::Awake, Some(0.3), None, 30.0);
        let jan = NaiveDate::from_ymd_opt(2027, 1, 1).unwrap().and_hms_opt(0, 0, 0).unwrap();
        m.record_check(jan, Verdict::Away, None, None, 30.0);
        m.record_check(jan, Verdict::Away, None, None, 30.0);
        let dec = std::fs::read_to_string(dir.path().join("checks-2026-12.csv")).unwrap();
        let janf = std::fs::read_to_string(dir.path().join("checks-2027-01.csv")).unwrap();
        assert_eq!(dec.lines().next(), Some("ts,verdict,ear,pitch,interval_s"));
        assert_eq!(dec.lines().count(), 2);
        assert_eq!(janf.matches("ts,verdict").count(), 1);
        assert_eq!(janf.lines().count(), 3);
        m.record_event(jan, "started", "");
        let ev = std::fs::read_to_string(dir.path().join("events.csv")).unwrap();
        assert_eq!(ev.lines().next(), Some("ts,kind,detail"));
    }

    #[test]
    fn malformed_row_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let m = Metrics::open(dir.path()).unwrap();
        m.record_alarm(at(22, 13, 0, 0), Trigger::Eyes, &Dismissed::Awake, 3.0, None);
        let p = dir.path().join("alarms.csv");
        let mut t = std::fs::read_to_string(&p).unwrap();
        t.push_str("garbage line with no commas\n");
        std::fs::write(&p, t).unwrap();
        assert_eq!(m.recent_alarms(10).len(), 1);
    }
}
