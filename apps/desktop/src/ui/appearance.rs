//! E05 · Thème clair ou sombre, choisi dans les réglages ou suivi sur le bureau.
//!
//! winit 0.30 ne connaît pas le thème du système sous Linux et egui retombe alors sur le
//! sombre. La préférence est donc lue par le portail XDG Settings, changements compris, et
//! devient le thème de repli d'egui : celui que montre le choix « Système ».
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use eframe::egui::{self, Theme, ThemePreference};
use zveno_core::t;

use super::{Zveno, theme};

/// Préférence : `clair`, `sombre`, vide pour suivre le système.
pub const APPEARANCE_KEY: &str = "apparence";

const NAMESPACE: &str = "org.freedesktop.appearance";
const SCHEME: &str = "color-scheme";

pub(super) fn from_key(key: &str) -> ThemePreference {
    match key {
        "clair" => ThemePreference::Light,
        "sombre" => ThemePreference::Dark,
        _ => ThemePreference::System,
    }
}

fn key(choice: ThemePreference) -> &'static str {
    match choice {
        ThemePreference::Light => "clair",
        ThemePreference::Dark => "sombre",
        ThemePreference::System => "",
    }
}

/// Valeur du portail : 1 demande le sombre, 0 (sans préférence) et 2 donnent le clair.
fn prefers_dark(value: u64) -> bool {
    value == 1
}

#[derive(Default)]
struct Shared {
    dark: AtomicBool,
    ctx: OnceLock<egui::Context>,
}

impl Shared {
    fn set(&self, dark: bool) {
        self.dark.store(dark, Ordering::SeqCst);
        self.apply();
    }

    fn apply(&self) {
        let Some(ctx) = self.ctx.get() else { return };
        let theme = Theme::from_dark_mode(self.dark.load(Ordering::SeqCst));
        ctx.options_mut(|o| o.fallback_theme = theme);
        ctx.request_repaint();
    }
}

/// Suit la préférence du bureau. Sans portail, « Système » reste clair.
pub struct Desktop(Arc<Shared>);

impl Desktop {
    /// À lancer avant la fenêtre : la réponse arrive en général avant la première image.
    pub fn watch() -> Self {
        let shared = Arc::new(Shared::default());
        let watched = shared.clone();
        // Sans fil disponible, seul le suivi du bureau est perdu.
        let _ = std::thread::Builder::new()
            .name("apparence".into())
            .spawn(move || {
                let _ = follow(&watched);
            });
        Self(shared)
    }

    pub fn attach(&self, ctx: &egui::Context) {
        let _ = self.0.ctx.set(ctx.clone());
        self.0.apply();
    }
}

/// Lit la préférence puis attend ses changements. Rend la main si le bus disparaît.
fn follow(shared: &Arc<Shared>) -> Result<(), dbus::Error> {
    use dbus::arg::{RefArg, Variant};
    let conn = dbus::blocking::LocalConnection::new_session()?;
    // Abonnement avant la lecture : aucun changement ne passe entre les deux.
    let changed = shared.clone();
    conn.add_match(
        dbus::message::MatchRule::new_signal("org.freedesktop.portal.Settings", "SettingChanged"),
        move |(namespace, name, value): (String, String, Variant<Box<dyn RefArg>>), _, _| {
            if namespace == NAMESPACE
                && name == SCHEME
                && let Some(value) = value.0.as_u64()
            {
                changed.set(prefers_dark(value));
            }
            true
        },
    )?;
    let proxy = conn.with_proxy(
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        Duration::from_secs(10),
    );
    // `Read` plutôt que `ReadOne`, absent des anciens portails : la valeur est emballée deux
    // fois. Un bureau sans cette préférence peut l'annoncer plus tard : continuer d'écouter.
    let read: Result<(Variant<Variant<u32>>,), _> = proxy.method_call(
        "org.freedesktop.portal.Settings",
        "Read",
        (NAMESPACE, SCHEME),
    );
    if let Ok((value,)) = read {
        shared.set(prefers_dark(value.0.0.into()));
    }
    loop {
        conn.process(Duration::from_secs(3600))?;
    }
}

impl Zveno {
    /// Choix retenu, à appliquer au lancement.
    pub fn appearance(&self) -> ThemePreference {
        self.appearance
    }

    pub fn set_appearance(&mut self, choice: ThemePreference, ctx: &egui::Context) {
        self.appearance = choice;
        ctx.set_theme(choice);
        self.save_preference(APPEARANCE_KEY, key(choice));
        ctx.request_repaint();
    }

    pub(super) fn appearance_settings(&mut self, ui: &mut egui::Ui) {
        theme::section(
            ui,
            t!("Apparence", "Appearance"),
            t!(
                "« Système » suit le mode clair ou sombre de votre bureau.",
                "“System” follows your desktop's light or dark mode."
            ),
        );
        let mut chosen = self.appearance;
        ui.horizontal_wrapped(|ui| {
            for (choice, label) in [
                (ThemePreference::System, t!("Système", "System")),
                (ThemePreference::Light, t!("Clair", "Light")),
                (ThemePreference::Dark, t!("Sombre", "Dark")),
            ] {
                ui.selectable_value(&mut chosen, choice, label);
            }
        });
        if chosen != self.appearance {
            self.set_appearance(chosen, ui.ctx());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cle_relue_a_l_identique_et_inconnue_ignoree() {
        for choice in [
            ThemePreference::System,
            ThemePreference::Light,
            ThemePreference::Dark,
        ] {
            assert_eq!(from_key(key(choice)), choice);
        }
        assert_eq!(from_key("violet"), ThemePreference::System);
    }

    #[test]
    fn systeme_suit_le_bureau_un_choix_fixe_l_ignore() {
        let ctx = egui::Context::default();
        theme::install(&ctx, None);
        let desktop = Desktop(Arc::default());
        // Réponse arrivée avant la fenêtre.
        desktop.0.set(prefers_dark(1));
        desktop.attach(&ctx);
        assert_eq!(ctx.theme(), Theme::Dark);
        for value in [0, 2] {
            desktop.0.set(prefers_dark(value));
            assert_eq!(ctx.theme(), Theme::Light);
        }
        ctx.set_theme(ThemePreference::Light);
        desktop.0.set(true);
        assert_eq!(ctx.theme(), Theme::Light);
        ctx.set_theme(ThemePreference::System);
        assert_eq!(ctx.theme(), Theme::Dark);
    }

    #[test]
    fn choix_applique_et_retenu() {
        let dir = std::env::temp_dir().join(format!("zveno-apparence-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (store, book) = crate::storage::Store::open(&dir).unwrap();
        let mut zveno = Zveno::new(store, book, || {});
        assert_eq!(zveno.appearance(), ThemePreference::System);
        let ctx = egui::Context::default();
        zveno.set_appearance(ThemePreference::Light, &ctx);
        assert_eq!(ctx.theme(), Theme::Light);
        let (store, book) = zveno.shutdown().unwrap();
        let mut zveno = Zveno::new(store, book, || {});
        assert_eq!(zveno.appearance(), ThemePreference::Light);
        zveno.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
