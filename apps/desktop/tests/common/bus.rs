//! Bus D-Bus privé, sans lien avec le bureau de la session.
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};

/// Arrêté à la destruction, même si une vérification échoue.
pub struct Bus {
    daemon: Child,
    pub address: String,
}

impl Bus {
    pub fn start() -> Self {
        let daemon = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address"])
            .stdout(Stdio::piped())
            .spawn()
            .expect("dbus-daemon");
        let mut bus = Self {
            daemon,
            address: String::new(),
        };
        let mut line = String::new();
        BufReader::new(bus.daemon.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        bus.address = line.trim().to_owned();
        bus
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}
