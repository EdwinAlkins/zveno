//! Notifications du bureau (`org.freedesktop.Notifications`), partagées par l'agenda (B02),
//! la surveillance de la capture (B03) et la détection de visio (B05).
use std::time::Duration;

use dbus::blocking::{BlockingSender, Proxy};

const SERVICE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

/// Envoie une notification sur un bus déjà ouvert. `actions` : paires (clé, libellé) ; la
/// clé `default` répond au clic sur la notification. Renvoie son identifiant, `None` si le
/// bureau ne répond pas.
pub fn send<T: BlockingSender>(
    bus: &T,
    summary: &str,
    body: &str,
    icon: &str,
    actions: &[(&str, &str)],
) -> Option<u32> {
    let actions: Vec<&str> = actions.iter().flat_map(|(k, l)| [*k, *l]).collect();
    let hints: dbus::arg::PropMap = Default::default();
    let proxy = Proxy::new(SERVICE, PATH, Duration::from_secs(2), bus);
    let (id,): (u32,) = proxy
        .method_call(
            SERVICE,
            "Notify",
            ("Zveno", 0u32, icon, summary, body, actions, hints, -1i32),
        )
        .ok()?;
    Some(id)
}

/// Notification sans action, envoyée depuis un fil à part pour ne jamais bloquer l'appelant.
/// Sans bus de session, rien ne se passe.
pub fn desktop(summary: String, body: String, icon: &'static str) {
    let _ = std::thread::Builder::new()
        .name("notification".into())
        .spawn(move || {
            if let Ok(bus) = dbus::blocking::Connection::new_session() {
                send(&bus, &summary, &body, icon, &[]);
            }
        });
}

/// Ouvre un lien `https://` dans le navigateur par défaut, par le portail du bureau
/// (fonctionne aussi sous Wayland et en bac à sable). Hors du fil de l'interface.
pub fn open_link(url: &str) {
    let Some(url) = crate::agenda::safe_link(url) else {
        return;
    };
    let _ = std::thread::Builder::new()
        .name("ouvrir-lien".into())
        .spawn(move || {
            let Ok(bus) = dbus::blocking::Connection::new_session() else {
                return;
            };
            let proxy = bus.with_proxy(
                "org.freedesktop.portal.Desktop",
                "/org/freedesktop/portal/desktop",
                Duration::from_secs(10),
            );
            let options = dbus::arg::PropMap::new();
            let opened: Result<(dbus::Path,), _> = proxy.method_call(
                "org.freedesktop.portal.OpenURI",
                "OpenURI",
                ("", url.as_str(), options),
            );
            if opened.is_err() {
                // Sans portail : l'ouvreur du bureau.
                let _ = std::process::Command::new("xdg-open").arg(&url).spawn();
            }
        });
}
