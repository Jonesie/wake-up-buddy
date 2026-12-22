//! Keyboard and mouse activity on this machine, from the compositor's
//! ext-idle-notify "input idle" signal. It only says "no input for 20 seconds"
//! or "input again"; it never sees what was typed.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::ext::idle_notify::v1::client::ext_idle_notification_v1::{self, ExtIdleNotificationV1};
use wayland_protocols::ext::idle_notify::v1::client::ext_idle_notifier_v1::ExtIdleNotifierV1;

/// Input within this long counts as "recent".
pub const IDLE_AFTER_MS: u32 = 20_000;

/// Start watching. The flag is true while there's been input in the last
/// 20 seconds. It starts true (just started, he's at the keyboard) and stays
/// false for good if the compositor can't tell us, so it never blocks alarms.
pub fn start() -> Arc<AtomicBool> {
    let recent = Arc::new(AtomicBool::new(true));
    let r = recent.clone();
    std::thread::spawn(move || {
        if let Err(e) = run(&r) {
            eprintln!("activity: not available ({e}); the camera alone decides");
        }
        r.store(false, Ordering::Relaxed);
    });
    recent
}

struct State {
    recent: Arc<AtomicBool>,
}

fn run(recent: &Arc<AtomicBool>) -> anyhow::Result<()> {
    let conn = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
    let qh = queue.handle();
    let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=8, ())?;
    let notifier: ExtIdleNotifierV1 = globals.bind(&qh, 1..=2, ())?;
    // Version 1 idle notifications are held off by idle inhibitors, and we
    // hold one while he's at the desk, so "input again" would never be
    // trustworthy. Only the version 2 input-only signal will do.
    anyhow::ensure!(notifier.version() >= 2, "compositor only has ext-idle-notify v1");
    let _n = notifier.get_input_idle_notification(IDLE_AFTER_MS, &seat, &qh, ());
    let mut state = State { recent: recent.clone() };
    loop {
        queue.blocking_dispatch(&mut state)?;
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(_: &mut Self, _: &wl_seat::WlSeat, _: wl_seat::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<ExtIdleNotifierV1, ()> for State {
    fn event(_: &mut Self, _: &ExtIdleNotifierV1, _: <ExtIdleNotifierV1 as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<ExtIdleNotificationV1, ()> for State {
    fn event(state: &mut Self, _: &ExtIdleNotificationV1, event: ext_idle_notification_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            ext_idle_notification_v1::Event::Idled => state.recent.store(false, Ordering::Relaxed),
            ext_idle_notification_v1::Event::Resumed => state.recent.store(true, Ordering::Relaxed),
            _ => {}
        }
    }
}
