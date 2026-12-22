//! Keep the screen from idling into lock while he's at the desk.

/// What the watcher needs. Both methods are idempotent.
pub trait Inhibit: Send {
    fn hold(&mut self);
    fn release(&mut self);
}

/// The raw mechanism: get a cookie, give it back.
pub trait InhibitBackend: Send {
    fn inhibit(&mut self) -> anyhow::Result<u32>;
    fn uninhibit(&mut self, cookie: u32);
}

pub struct Inhibitor<B: InhibitBackend> {
    backend: B,
    cookie: Option<u32>,
}

impl<B: InhibitBackend> Inhibitor<B> {
    pub fn new(backend: B) -> Self {
        Self { backend, cookie: None }
    }
}

impl<B: InhibitBackend> Inhibit for Inhibitor<B> {
    fn hold(&mut self) {
        if self.cookie.is_none() {
            match self.backend.inhibit() {
                Ok(c) => self.cookie = Some(c),
                Err(e) => eprintln!("inhibit: {e}"),
            }
        }
    }
    fn release(&mut self) {
        if let Some(c) = self.cookie.take() {
            self.backend.uninhibit(c);
        }
    }
}

impl<B: InhibitBackend> Drop for Inhibitor<B> {
    fn drop(&mut self) {
        self.release();
    }
}

/// org.freedesktop.ScreenSaver over the session bus (COSMIC provides it).
/// The inhibit lasts as long as this connection, so it's kept open.
pub struct ScreenSaverDbus {
    conn: zbus::blocking::Connection,
}

const DEST: &str = "org.freedesktop.ScreenSaver";
const PATH: &str = "/org/freedesktop/ScreenSaver";

impl ScreenSaverDbus {
    pub fn new() -> anyhow::Result<Self> {
        Ok(Self { conn: zbus::blocking::Connection::session()? })
    }
}

impl InhibitBackend for ScreenSaverDbus {
    fn inhibit(&mut self) -> anyhow::Result<u32> {
        let reply = self.conn.call_method(Some(DEST), PATH, Some(DEST), "Inhibit", &("wake-up-buddy", "watching for dozing"))?;
        Ok(reply.body().deserialize::<u32>()?)
    }
    fn uninhibit(&mut self, cookie: u32) {
        if let Err(e) = self.conn.call_method(Some(DEST), PATH, Some(DEST), "UnInhibit", &(cookie,)) {
            eprintln!("uninhibit: {e}");
        }
    }
}

/// Fallback when there's no ScreenSaver service: hold a systemd idle inhibitor.
pub struct SystemdInhibit {
    child: Option<std::process::Child>,
}

impl InhibitBackend for SystemdInhibit {
    fn inhibit(&mut self) -> anyhow::Result<u32> {
        let c = std::process::Command::new("systemd-inhibit")
            .args(["--what=idle", "--who=wake-up-buddy", "--why=watching for dozing", "sleep", "infinity"])
            .spawn()?;
        let id = c.id();
        self.child = Some(c);
        Ok(id)
    }
    fn uninhibit(&mut self, _cookie: u32) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// The best available inhibitor for this desktop.
pub fn system_inhibitor() -> Box<dyn Inhibit> {
    match ScreenSaverDbus::new() {
        Ok(d) => Box::new(Inhibitor::new(d)),
        Err(e) => {
            eprintln!("inhibit: no session bus ({e}); using systemd-inhibit");
            Box::new(Inhibitor::new(SystemdInhibit { child: None }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<Vec<String>>>);
    struct Fake(Log);
    impl InhibitBackend for Fake {
        fn inhibit(&mut self) -> anyhow::Result<u32> {
            self.0 .0.lock().unwrap().push("inhibit".into());
            Ok(42)
        }
        fn uninhibit(&mut self, cookie: u32) {
            self.0 .0.lock().unwrap().push(format!("uninhibit {cookie}"));
        }
    }

    #[test]
    fn hold_twice_inhibits_once() {
        let log = Log::default();
        let mut i = Inhibitor::new(Fake(log.clone()));
        i.hold();
        i.hold();
        assert_eq!(*log.0.lock().unwrap(), vec!["inhibit"]);
    }

    #[test]
    fn release_uses_cookie() {
        let log = Log::default();
        let mut i = Inhibitor::new(Fake(log.clone()));
        i.hold();
        i.release();
        i.release();
        assert_eq!(*log.0.lock().unwrap(), vec!["inhibit", "uninhibit 42"]);
    }

    #[test]
    fn release_without_hold_does_nothing() {
        let log = Log::default();
        let mut i = Inhibitor::new(Fake(log.clone()));
        i.release();
        assert!(log.0.lock().unwrap().is_empty());
    }

    #[test]
    #[ignore = "needs a desktop session bus"]
    fn dbus_inhibit_round_trip() {
        let mut d = ScreenSaverDbus::new().unwrap();
        let c = d.inhibit().unwrap();
        assert!(c > 0);
        d.uninhibit(c);
    }
}
