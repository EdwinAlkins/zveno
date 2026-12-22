//! Réaffichage de la fenêtre par D-Bus. Le verrou du dossier appartient à `Store`.
//!
//! Le carnet peut vivre en arrière-plan, fenêtre masquée. Le relancer depuis le menu des
//! applications ne doit pas ouvrir une seconde instance sur la même base (deux écrivains,
//! deux captures) : la seconde demande à la première de se montrer, puis s'arrête. Le nom
//! réservé sur le bus de session dépend du dossier, pour que des essais sur un dossier
//! jetable (`--dossier`) restent possibles à côté du carnet habituel.
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dbus::blocking::LocalConnection;
use dbus::channel::{MatchingReceiver, Sender as _};
use dbus::message::MatchRule;

const PATH: &str = "/io/github/zveno/Zveno";
const IFACE: &str = "io.github.zveno.Zveno";

/// Nom de bus propre au dossier : FNV-1a du chemin, en hexadécimal.
pub fn bus_name(dir: &Path) -> String {
    bus_name_for(IFACE, dir)
}

pub(crate) fn bus_name_for(iface: &str, dir: &Path) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in dir.as_os_str().as_encoded_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{iface}.d{hash:016x}")
}

/// Vrai si un programme du bus de session tient ce nom. Faux sans bus.
pub(crate) fn name_taken(name: &str) -> bool {
    let Some(conn) = connect(None) else {
        return false;
    };
    conn.with_proxy(
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        Duration::from_secs(2),
    )
    .method_call::<(bool,), _, _, _>("org.freedesktop.DBus", "NameHasOwner", (name,))
    .is_ok_and(|(taken,)| taken)
}

/// Ce que la relance demande à l'instance déjà ouverte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wake {
    /// Réafficher la fenêtre.
    Show,
    /// Réafficher la fenêtre et ouvrir la barre centrale (`--palette`, raccourci global).
    Palette,
}

impl Wake {
    fn method(self) -> &'static str {
        match self {
            Self::Show => "Show",
            Self::Palette => "Palette",
        }
    }
}

pub enum Start {
    /// Cette instance est la seule : `shown` reçoit les demandes d'affichage.
    First(Instance),
    /// Une instance tournait déjà et vient d'être réaffichée.
    Shown,
    /// Bus ou fenêtre indisponible. L'ouverture reste soumise au verrou du dossier.
    Unavailable,
}

pub struct Instance {
    pub shown: Receiver<Wake>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Instance {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Réserve le nom du dossier, ou réaffiche l'instance qui le tient.
pub fn start(dir: &Path, wake: Wake, notify: impl Fn() + Send + 'static) -> Start {
    start_with(None, dir, wake, notify)
}

/// Même chose sur un bus donné (essais).
pub fn start_on(address: Option<String>, dir: &Path, notify: impl Fn() + Send + 'static) -> Start {
    start_with(address, dir, Wake::Show, notify)
}

/// Réserve le nom du dossier ; s'il est pris, transmet `wake` à l'instance qui le tient.
pub fn start_with(
    address: Option<String>,
    dir: &Path,
    wake: Wake,
    notify: impl Fn() + Send + 'static,
) -> Start {
    let name = bus_name(dir);
    let (ready_tx, ready) = channel();
    let (shown_tx, shown) = channel();
    let stop = Arc::new(AtomicBool::new(false));
    let thread = {
        let stop = stop.clone();
        let name = name.clone();
        let address = address.clone();
        std::thread::Builder::new()
            .name("instance".into())
            .spawn(move || serve(address, name, ready_tx, shown_tx, notify, stop))
            .ok()
    };
    match ready.recv_timeout(Duration::from_secs(3)) {
        Ok(true) => Start::First(Instance {
            shown,
            stop,
            thread,
        }),
        Ok(false) => {
            if let Some(t) = thread {
                let _ = t.join();
            }
            if show_existing(address.as_deref(), &name, wake) {
                Start::Shown
            } else {
                Start::Unavailable
            }
        }
        Err(_) => {
            stop.store(true, Ordering::SeqCst);
            Start::Unavailable
        }
    }
}

fn connect(address: Option<&str>) -> Option<LocalConnection> {
    match address {
        Some(a) => LocalConnection::new_address(a).ok(),
        None => LocalConnection::new_session().ok(),
    }
}

fn show_existing(address: Option<&str>, name: &str, wake: Wake) -> bool {
    let Some(conn) = connect(address) else {
        return false;
    };
    conn.with_proxy(name, PATH, Duration::from_secs(2))
        .method_call::<(), _, _, _>(IFACE, wake.method(), ())
        .is_ok()
}

fn serve(
    address: Option<String>,
    name: String,
    ready: Sender<bool>,
    shown: Sender<Wake>,
    notify: impl Fn() + Send + 'static,
    stop: Arc<AtomicBool>,
) {
    let Some(conn) = connect(address.as_deref()) else {
        let _ = ready.send(false);
        return;
    };
    // Sans file d'attente : si le nom est pris, une autre instance tient ce dossier.
    use dbus::blocking::stdintf::org_freedesktop_dbus::RequestNameReply;
    match conn.request_name(name.as_str(), false, false, true) {
        Ok(RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner) => {}
        _ => {
            let _ = ready.send(false);
            return;
        }
    }
    let notify = Arc::new(Mutex::new(notify));
    {
        let notify = notify.clone();
        conn.start_receive(
            MatchRule::new_method_call(),
            Box::new(move |msg, conn| {
                let wake = match msg.member().as_deref() {
                    Some("Show") => Some(Wake::Show),
                    Some("Palette") => Some(Wake::Palette),
                    _ => None,
                };
                if msg.path().as_deref() == Some(PATH)
                    && msg.interface().as_deref() == Some(IFACE)
                    && let Some(wake) = wake
                {
                    let _ = shown.send(wake);
                    if let Ok(notify) = notify.lock() {
                        notify();
                    }
                    let _ = conn.send(msg.method_return());
                }
                true
            }),
        );
    }
    let _ = ready.send(true);
    while !stop.load(Ordering::SeqCst) {
        if conn.process(Duration::from_millis(200)).is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nom_valide_et_propre_au_dossier() {
        let a = bus_name(Path::new("/home/x/.local/share/zveno"));
        let b = bus_name(Path::new("/tmp/essai"));
        assert_ne!(a, b);
        assert!(a.starts_with("io.github.zveno.Zveno.d"));
        assert_eq!(a.len(), IFACE.len() + 2 + 16);
        assert!(
            a.split('.')
                .all(|e| !e.is_empty() && !e.starts_with(|c: char| c.is_ascii_digit()))
        );
    }
}
