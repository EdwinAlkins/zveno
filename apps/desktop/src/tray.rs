//! B01 · Icône dans la barre du haut (StatusNotifierItem et menu dbusmenu).
//!
//! Le protocole est celui de KDE, repris par l'extension AppIndicator d'Ubuntu et la plupart
//! des bureaux. Écrit avec la bibliothèque `dbus` déjà présente (ADR 001 : pas de nouvelle
//! pile D-Bus). Un thread possède la connexion : il répond au bureau, envoie les clics à
//! l'interface par une file et suit l'état de la capture qu'elle publie. L'icône ne démarre
//! jamais une capture seule : « Enregistrer… » et « Reprendre… » ouvrent la fenêtre de
//! confirmation des sources.
use carnet_core::lang::{Lang, lang};
use carnet_core::t;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use dbus::arg::{PropMap, RefArg, Variant};
use dbus::blocking::LocalConnection;
use dbus::channel::{MatchingReceiver, Sender as _};
use dbus::message::MatchRule;
use dbus::{Message, MessageType};

const ITEM_PATH: &str = "/StatusNotifierItem";
const MENU_PATH: &str = "/MenuBar";
const ITEM_IFACE: &str = "org.kde.StatusNotifierItem";
const MENU_IFACE: &str = "com.canonical.dbusmenu";
const PROPS_IFACE: &str = "org.freedesktop.DBus.Properties";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";

/// État de la capture vu par l'icône.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TrayPhase {
    #[default]
    Idle,
    Active,
    Paused,
}

/// Ce que l'interface publie pour l'icône.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TrayState {
    pub phase: TrayPhase,
    /// Une note est ouverte : l'enregistrement est possible.
    pub note: bool,
}

/// Clic reçu dans le menu de l'icône.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayCommand {
    Open,
    Record,
    Pause,
    Resume,
    Stop,
    /// Note l'instant de la capture dans la note, sans ouvrir la fenêtre.
    Mark,
    Quit,
}

/// Entrées du menu pour un état : identifiant, libellé, actif, commande.
pub fn menu(state: TrayState) -> Vec<(i32, &'static str, bool, TrayCommand)> {
    let mut items = vec![(1, t!("Ouvrir Zveno", "Open Zveno"), true, TrayCommand::Open)];
    match state.phase {
        TrayPhase::Idle => items.push((
            2,
            t!("Enregistrer…", "Record…"),
            state.note,
            TrayCommand::Record,
        )),
        TrayPhase::Active => {
            items.push((
                6,
                t!("Marquer ce moment", "Mark this moment"),
                true,
                TrayCommand::Mark,
            ));
            items.push((3, "Pause", true, TrayCommand::Pause));
            items.push((5, t!("Arrêter", "Stop"), true, TrayCommand::Stop));
        }
        TrayPhase::Paused => {
            items.push((4, t!("Reprendre…", "Resume…"), true, TrayCommand::Resume));
            items.push((5, t!("Arrêter", "Stop"), true, TrayCommand::Stop));
        }
    }
    items.push((9, t!("Quitter", "Quit"), true, TrayCommand::Quit));
    items
}

fn icon(state: TrayState) -> (&'static str, &'static str) {
    match state.phase {
        // « Passive » masquerait l'icône : l'extension Ubuntu AppIndicators cache ces éléments.
        TrayPhase::Idle => ("audio-input-microphone-symbolic", "Active"),
        TrayPhase::Active => ("media-record-symbolic", "Active"),
        TrayPhase::Paused => ("media-playback-pause-symbolic", "Active"),
    }
}

fn tooltip(state: TrayState) -> &'static str {
    match state.phase {
        TrayPhase::Idle => t!("Zveno · aucune capture", "Zveno · not recording"),
        TrayPhase::Active => t!("Zveno · capture en cours", "Zveno · recording"),
        TrayPhase::Paused => t!("Zveno · capture en pause", "Zveno · recording paused"),
    }
}

fn var<T: RefArg + 'static>(value: T) -> Variant<Box<dyn RefArg>> {
    Variant(Box::new(value))
}

fn item_props(state: TrayState) -> PropMap {
    let (name, status) = icon(state);
    let mut p = PropMap::new();
    p.insert("Category".into(), var("ApplicationStatus".to_owned()));
    p.insert("Id".into(), var("zveno".to_owned()));
    p.insert("Title".into(), var("Zveno".to_owned()));
    p.insert("Status".into(), var(status.to_owned()));
    p.insert("IconName".into(), var(name.to_owned()));
    p.insert("IconThemePath".into(), var(String::new()));
    p.insert("AttentionIconName".into(), var(String::new()));
    p.insert("OverlayIconName".into(), var(String::new()));
    p.insert("WindowId".into(), var(0i32));
    p.insert("ItemIsMenu".into(), var(true));
    p.insert(
        "Menu".into(),
        var(dbus::Path::from(MENU_PATH).into_static()),
    );
    let pixmaps: Vec<(i32, i32, Vec<u8>)> = Vec::new();
    p.insert(
        "ToolTip".into(),
        var((
            String::new(),
            pixmaps,
            "Zveno".to_owned(),
            tooltip(state).to_owned(),
        )),
    );
    p
}

fn menu_props() -> PropMap {
    let mut p = PropMap::new();
    p.insert("Version".into(), var(3u32));
    p.insert("TextDirection".into(), var("ltr".to_owned()));
    p.insert("Status".into(), var("normal".to_owned()));
    p.insert("IconThemePath".into(), var(Vec::<String>::new()));
    p
}

type Node = (i32, PropMap, Vec<Variant<Box<dyn RefArg>>>);
type MenuEvent = (i32, String, Variant<Box<dyn RefArg>>, u32);

fn entry(label: &str, enabled: bool) -> PropMap {
    let mut p = PropMap::new();
    p.insert("label".into(), var(label.to_owned()));
    p.insert("enabled".into(), var(enabled));
    p.insert("visible".into(), var(true));
    p
}

fn layout(state: TrayState) -> Node {
    let mut root = PropMap::new();
    root.insert("children-display".into(), var("submenu".to_owned()));
    let children = menu(state)
        .into_iter()
        .map(|(id, label, enabled, _)| {
            var((
                id,
                entry(label, enabled),
                Vec::<Variant<Box<dyn RefArg>>>::new(),
            ))
        })
        .collect();
    (0, root, children)
}

const INTROSPECT: &str = r#"<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd">
<node>
 <interface name="org.kde.StatusNotifierItem">
  <property name="Category" type="s" access="read"/><property name="Id" type="s" access="read"/>
  <property name="Title" type="s" access="read"/><property name="Status" type="s" access="read"/>
  <property name="IconName" type="s" access="read"/><property name="IconThemePath" type="s" access="read"/>
  <property name="AttentionIconName" type="s" access="read"/><property name="OverlayIconName" type="s" access="read"/>
  <property name="WindowId" type="i" access="read"/><property name="ItemIsMenu" type="b" access="read"/>
  <property name="Menu" type="o" access="read"/><property name="ToolTip" type="(sa(iiay)ss)" access="read"/>
  <method name="Activate"><arg type="i" direction="in"/><arg type="i" direction="in"/></method>
  <method name="SecondaryActivate"><arg type="i" direction="in"/><arg type="i" direction="in"/></method>
  <method name="ContextMenu"><arg type="i" direction="in"/><arg type="i" direction="in"/></method>
  <method name="Scroll"><arg type="i" direction="in"/><arg type="s" direction="in"/></method>
  <signal name="NewIcon"/><signal name="NewToolTip"/><signal name="NewStatus"><arg type="s"/></signal>
 </interface>
 <interface name="com.canonical.dbusmenu">
  <property name="Version" type="u" access="read"/><property name="TextDirection" type="s" access="read"/>
  <property name="Status" type="s" access="read"/><property name="IconThemePath" type="as" access="read"/>
  <method name="GetLayout"><arg type="i" direction="in"/><arg type="i" direction="in"/><arg type="as" direction="in"/><arg type="u" direction="out"/><arg type="(ia{sv}av)" direction="out"/></method>
  <method name="GetGroupProperties"><arg type="ai" direction="in"/><arg type="as" direction="in"/><arg type="a(ia{sv})" direction="out"/></method>
  <method name="GetProperty"><arg type="i" direction="in"/><arg type="s" direction="in"/><arg type="v" direction="out"/></method>
  <method name="Event"><arg type="i" direction="in"/><arg type="s" direction="in"/><arg type="v" direction="in"/><arg type="u" direction="in"/></method>
  <method name="EventGroup"><arg type="a(isvu)" direction="in"/><arg type="ai" direction="out"/></method>
  <method name="AboutToShow"><arg type="i" direction="in"/><arg type="b" direction="out"/></method>
  <method name="AboutToShowGroup"><arg type="ai" direction="in"/><arg type="ai" direction="out"/><arg type="ai" direction="out"/></method>
  <signal name="LayoutUpdated"><arg type="u"/><arg type="i"/></signal>
  <signal name="ItemsPropertiesUpdated"><arg type="a(ia{sv})"/><arg type="a(ias)"/></signal>
 </interface>
 <interface name="org.freedesktop.DBus.Properties">
  <method name="Get"><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="v" direction="out"/></method>
  <method name="GetAll"><arg type="s" direction="in"/><arg type="a{sv}" direction="out"/></method>
 </interface>
</node>"#;

struct Shared {
    state: TrayState,
    lang: Lang,
    revision: u32,
}

/// Icône en marche. La lâcher arrête le thread et retire l'icône.
pub struct Tray {
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    pub commands: Receiver<TrayCommand>,
}

/// Masquer une fenêtre est impossible sous Wayland (winit l'ignore) : fermer doit alors
/// quitter, sinon la croix et « Quitter » du dock ne font rien.
pub fn can_hide_window() -> bool {
    let set = |name: &str| std::env::var(name).is_ok_and(|v| !v.is_empty());
    !(set("WAYLAND_DISPLAY") || set("WAYLAND_SOCKET"))
}

impl Tray {
    /// Session courante. `None` si le bus ou l'observateur d'icônes manque : sous GNOME,
    /// l'extension « Ubuntu AppIndicators » doit être activée.
    pub fn start(notify: impl Fn() + Send + 'static) -> Option<Self> {
        Self::start_on(None, notify)
    }

    /// `address` : bus privé pour les essais, sinon la session.
    pub fn start_on(address: Option<String>, notify: impl Fn() + Send + 'static) -> Option<Self> {
        let shared = Arc::new(Mutex::new(Shared {
            state: TrayState::default(),
            lang: lang(),
            revision: 1,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, commands) = channel();
        let (ready_tx, ready) = channel();
        let thread = {
            let shared = shared.clone();
            let stop = stop.clone();
            std::thread::Builder::new()
                .name("icone".into())
                .spawn(move || run(address, shared, stop, tx, ready_tx, notify))
                .ok()?
        };
        if ready.recv_timeout(Duration::from_secs(5)) != Ok(true) {
            stop.store(true, Ordering::SeqCst);
            let _ = thread.join();
            return None;
        }
        Some(Self {
            shared,
            stop,
            thread: Some(thread),
            commands,
        })
    }

    /// À appeler à chaque image : ne réveille le bureau que si l'état ou la langue change.
    pub fn publish(&self, state: TrayState) {
        if let Ok(mut s) = self.shared.lock()
            && (s.state != state || s.lang != lang())
        {
            s.state = state;
            s.lang = lang();
            s.revision += 1;
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(
    address: Option<String>,
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
    commands: Sender<TrayCommand>,
    ready: Sender<bool>,
    notify: impl Fn() + Send + 'static,
) {
    let conn = match &address {
        Some(a) => LocalConnection::new_address(a),
        None => LocalConnection::new_session(),
    };
    let Ok(conn) = conn else {
        let _ = ready.send(false);
        return;
    };
    let name = format!("org.kde.StatusNotifierItem-{}-1", std::process::id());
    if conn.request_name(name.as_str(), false, true, true).is_err() {
        let _ = ready.send(false);
        return;
    }
    let notify = Arc::new(notify);
    {
        let shared = shared.clone();
        let notify = notify.clone();
        conn.start_receive(
            MatchRule::new_method_call(),
            Box::new(move |msg, conn| {
                let state = shared.lock().map(|s| (s.state, s.revision));
                if let Ok((state, revision)) = state
                    && let Some(reply) = answer(&msg, state, revision, &commands, &*notify)
                {
                    let _ = conn.send(reply);
                }
                true
            }),
        );
    }
    let registered = conn
        .with_proxy(WATCHER, "/StatusNotifierWatcher", Duration::from_secs(2))
        .method_call::<(), _, _, _>(WATCHER, "RegisterStatusNotifierItem", (name.as_str(),))
        .is_ok();
    let _ = ready.send(registered);
    if !registered {
        return;
    }
    let mut seen = shared.lock().map_or(1, |s| s.revision);
    while !stop.load(Ordering::SeqCst) {
        if conn.process(Duration::from_millis(200)).is_err() {
            break;
        }
        let Ok((state, revision)) = shared.lock().map(|s| (s.state, s.revision)) else {
            break;
        };
        if revision != seen {
            seen = revision;
            for signal in changed(state, revision) {
                let _ = conn.send(signal);
            }
        }
    }
}

/// Signaux qui demandent au bureau de relire l'icône et le menu.
fn changed(state: TrayState, revision: u32) -> Vec<Message> {
    let (_, status) = icon(state);
    let mut out = Vec::new();
    if let Ok(m) = Message::new_signal(ITEM_PATH, ITEM_IFACE, "NewIcon") {
        out.push(m);
    }
    if let Ok(m) = Message::new_signal(ITEM_PATH, ITEM_IFACE, "NewToolTip") {
        out.push(m);
    }
    if let Ok(m) = Message::new_signal(ITEM_PATH, ITEM_IFACE, "NewStatus") {
        out.push(m.append1(status));
    }
    if let Ok(m) = Message::new_signal(MENU_PATH, MENU_IFACE, "LayoutUpdated") {
        out.push(m.append2(revision, 0i32));
    }
    out
}

/// Réponse à un appel du bureau. Toute erreur de lecture donne une erreur D-Bus.
fn answer(
    msg: &Message,
    state: TrayState,
    revision: u32,
    commands: &Sender<TrayCommand>,
    notify: &dyn Fn(),
) -> Option<Message> {
    if msg.msg_type() != MessageType::MethodCall {
        return None;
    }
    let path = msg.path()?;
    let iface = msg.interface().map(|i| i.to_string()).unwrap_or_default();
    let member = msg.member()?.to_string();
    let invalid = || {
        Some(msg.error(
            &"org.freedesktop.DBus.Error.InvalidArgs".into(),
            c"arguments invalides",
        ))
    };
    let send = |command| {
        if commands.send(command).is_ok() {
            notify();
        }
    };
    match (&*path, iface.as_str(), member.as_str()) {
        (_, "org.freedesktop.DBus.Introspectable", "Introspect") => {
            Some(msg.method_return().append1(INTROSPECT))
        }
        (_, PROPS_IFACE, "GetAll") => {
            let target: &str = msg.read1().ok()?;
            Some(msg.method_return().append1(props(&path, target, state)))
        }
        (_, PROPS_IFACE, "Get") => {
            let Ok((target, name)) = msg.read2::<&str, &str>() else {
                return invalid();
            };
            match props(&path, target, state).remove(name) {
                Some(value) => Some(msg.method_return().append1(value)),
                None => invalid(),
            }
        }
        (ITEM_PATH, ITEM_IFACE, "Activate" | "SecondaryActivate") => {
            send(TrayCommand::Open);
            Some(msg.method_return())
        }
        (ITEM_PATH, ITEM_IFACE, "ContextMenu" | "Scroll") => Some(msg.method_return()),
        (MENU_PATH, MENU_IFACE, "GetLayout") => {
            Some(msg.method_return().append2(revision, layout(state)))
        }
        (MENU_PATH, MENU_IFACE, "GetGroupProperties") => {
            let ids: Vec<i32> = msg.read1().unwrap_or_default();
            let rows: Vec<(i32, PropMap)> = menu(state)
                .into_iter()
                .filter(|(id, ..)| ids.is_empty() || ids.contains(id))
                .map(|(id, label, enabled, _)| (id, entry(label, enabled)))
                .collect();
            Some(msg.method_return().append1(rows))
        }
        (MENU_PATH, MENU_IFACE, "GetProperty") => {
            let Ok((id, name)) = msg.read2::<i32, &str>() else {
                return invalid();
            };
            let mut found = menu(state)
                .into_iter()
                .find(|(i, ..)| *i == id)
                .map(|(_, label, enabled, _)| entry(label, enabled))?;
            match found.remove(name) {
                Some(value) => Some(msg.method_return().append1(value)),
                None => invalid(),
            }
        }
        (MENU_PATH, MENU_IFACE, "Event") => {
            let mut args = msg.iter_init();
            let id: i32 = args.read().ok()?;
            let event: &str = args.read().ok()?;
            if event == "clicked"
                && let Some((.., command)) = menu(state)
                    .into_iter()
                    .find(|(i, _, enabled, _)| *i == id && *enabled)
            {
                send(command);
            }
            Some(msg.method_return())
        }
        (MENU_PATH, MENU_IFACE, "EventGroup") => {
            let events: Vec<MenuEvent> = msg.read1().unwrap_or_default();
            for (id, event, ..) in events {
                if event == "clicked"
                    && let Some((.., command)) = menu(state)
                        .into_iter()
                        .find(|(i, _, enabled, _)| *i == id && *enabled)
                {
                    send(command);
                }
            }
            Some(msg.method_return().append1(Vec::<i32>::new()))
        }
        (MENU_PATH, MENU_IFACE, "AboutToShow") => Some(msg.method_return().append1(false)),
        (MENU_PATH, MENU_IFACE, "AboutToShowGroup") => Some(
            msg.method_return()
                .append2(Vec::<i32>::new(), Vec::<i32>::new()),
        ),
        _ => Some(msg.error(
            &"org.freedesktop.DBus.Error.UnknownMethod".into(),
            c"méthode inconnue",
        )),
    }
}

fn props(path: &str, iface: &str, state: TrayState) -> PropMap {
    match (path, iface) {
        (ITEM_PATH, ITEM_IFACE) => item_props(state),
        (MENU_PATH, MENU_IFACE) => menu_props(),
        _ => HashMap::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_suit_la_capture_sans_jamais_demarrer_seul() {
        let idle = menu(TrayState {
            phase: TrayPhase::Idle,
            note: false,
        });
        assert_eq!(
            idle.iter().map(|e| (e.1, e.2)).collect::<Vec<_>>(),
            [
                ("Ouvrir Zveno", true),
                ("Enregistrer…", false),
                ("Quitter", true)
            ]
        );
        let active = menu(TrayState {
            phase: TrayPhase::Active,
            note: true,
        });
        assert!(active.iter().any(|e| e.3 == TrayCommand::Pause));
        assert!(active.iter().any(|e| e.1 == "Marquer ce moment"));
        assert!(active.iter().all(|e| e.3 != TrayCommand::Record));
        let paused = menu(TrayState {
            phase: TrayPhase::Paused,
            note: true,
        });
        assert!(paused.iter().any(|e| e.1 == "Reprendre…"));
    }
}
