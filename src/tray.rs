//! Tray icon: status, open the window, pause, test alarm, quit.

use crate::watcher::{Handle, Status};
use ksni::menu::StandardItem;
use ksni::{MenuItem, Tray};
use std::time::Duration;

pub struct BuddyTray {
    pub handle: Handle,
    pub status: Status,
}

fn label(s: Status) -> &'static str {
    match s {
        Status::Watching => "Watching",
        Status::Away => "You're away",
        Status::Paused => "Paused",
        Status::OffHours => "Outside work hours",
    }
}

fn spawn_self(arg: &str) {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).arg(arg).spawn();
    }
}

impl Tray for BuddyTray {
    fn id(&self) -> String {
        "wake-up-buddy".into()
    }
    fn title(&self) -> String {
        format!("Wake Up Buddy: {}", label(self.status))
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        crate::icon::tray_pixmaps()
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        spawn_self("window");
    }
    fn menu(&self) -> Vec<MenuItem<Self>> {
        vec![
            StandardItem { label: label(self.status).into(), enabled: false, ..Default::default() }.into(),
            MenuItem::Separator,
            StandardItem {
                label: "Open Wake Up Buddy".into(),
                activate: Box::new(|_| spawn_self("window")),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Pause 1 hour".into(),
                activate: Box::new(|t: &mut Self| {
                    t.handle.pause(Duration::from_secs(3600));
                    t.status = Status::Paused;
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Resume".into(),
                enabled: self.status == Status::Paused,
                activate: Box::new(|t: &mut Self| t.handle.resume()),
                ..Default::default()
            }
            .into(),
            StandardItem { label: "Test alarm".into(), activate: Box::new(|_| spawn_self("test-alarm")), ..Default::default() }.into(),
            MenuItem::Separator,
            StandardItem { label: "Quit".into(), activate: Box::new(|t: &mut Self| t.handle.stop()), ..Default::default() }.into(),
        ]
    }
}
