//! Surveillance de logind indépendante de la fréquence de rafraîchissement d'egui.

use std::time::Duration;

use carnet_core::t;

use dbus::arg::{PropMap, prop_cast};
use dbus::blocking::{Connection, stdintf::org_freedesktop_dbus::Properties};
use dbus::message::MatchRule;

const SERVICE: &str = "org.freedesktop.login1";
const ROOT: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";
const SESSION: &str = "org.freedesktop.login1.Session";
const TIMEOUT: Duration = Duration::from_secs(2);
fn unavailable() -> &'static str {
    t!(
        "Surveillance du verrouillage et de la veille indisponible.",
        "Cannot watch for screen lock and sleep."
    )
}
fn interrupted() -> &'static str {
    t!(
        "Session verrouillée, inactive ou en veille. Confirmez la reprise.",
        "Session locked, inactive or asleep. Confirm to resume."
    )
}

pub(super) struct Session(Connection);

impl Session {
    pub fn watch() -> Result<Self, &'static str> {
        let connection = Connection::new_system().map_err(|_| unavailable())?;
        let manager = connection.with_proxy(SERVICE, ROOT, TIMEOUT);
        // Lancé depuis un terminal ou un éditeur, le processus vit dans une unité d'application
        // hors de toute session : GetSessionByPID échoue. « auto » désigne la session de
        // l'appelant, sinon la session graphique de l'utilisateur.
        let id = std::env::var("XDG_SESSION_ID").unwrap_or_else(|_| "auto".into());
        let (path,): (dbus::Path<'static>,) = manager
            .method_call(MANAGER, "GetSession", (id,))
            .map_err(|_| unavailable())?;

        // S'abonner avant de lire l'état initial. Un déverrouillage ne relance jamais le son.
        for rule in [
            MatchRule::new_signal(MANAGER, "PrepareForSleep").with_path(ROOT),
            MatchRule::new_signal(SESSION, "Lock").with_path(path.clone()),
            MatchRule::new_signal("org.freedesktop.DBus.Properties", "PropertiesChanged")
                .with_path(path.clone()),
        ] {
            connection
                .add_match_no_cb(&rule.with_sender(SERVICE).match_str())
                .map_err(|_| unavailable())?;
        }
        connection.add_match_no_cb(
            "type='signal',sender='org.freedesktop.DBus',member='NameOwnerChanged',arg0='org.freedesktop.login1'",
        ).map_err(|_| unavailable())?;
        let session = connection.with_proxy(SERVICE, path, TIMEOUT);
        if !session
            .get::<bool>(SESSION, "Active")
            .map_err(|_| unavailable())?
            || session
                .get::<bool>(SESSION, "LockedHint")
                .map_err(|_| unavailable())?
            || manager
                .get::<bool>(MANAGER, "PreparingForSleep")
                .map_err(|_| unavailable())?
        {
            return Err(interrupted());
        }
        Ok(Self(connection))
    }

    pub fn check(&self) -> Result<(), &'static str> {
        while let Some(message) = self
            .0
            .channel()
            .blocking_pop_message(Duration::ZERO)
            .map_err(|_| unavailable())?
        {
            check_signal(&message)?;
        }
        Ok(())
    }
}

fn check_signal(message: &dbus::Message) -> Result<(), &'static str> {
    match message.member().as_deref() {
        Some("Lock" | "PrepareForSleep") => Err(interrupted()),
        Some("NameOwnerChanged" | "Disconnected") => Err(unavailable()),
        Some("PropertiesChanged") => {
            let (interface, changed, invalidated) = message
                .read3::<String, PropMap, Vec<String>>()
                .map_err(|_| unavailable())?;
            if interface == SESSION
                && (prop_cast::<bool>(&changed, "LockedHint") == Some(&true)
                    || prop_cast::<bool>(&changed, "Active") == Some(&false)
                    || invalidated
                        .iter()
                        .any(|key| matches!(key.as_str(), "LockedHint" | "Active")))
            {
                return Err(interrupted());
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dbus::arg::Variant;

    #[test]
    fn verrouillage_changement_de_session_et_veille_interrompent_le_flux() {
        let signal =
            |interface, member| dbus::Message::new_signal(ROOT, interface, member).unwrap();
        for message in [
            signal(SESSION, "Lock"),
            signal(MANAGER, "PrepareForSleep").append1(true),
            signal(MANAGER, "PrepareForSleep").append1(false),
        ] {
            assert_eq!(check_signal(&message), Err(interrupted()));
        }
        for (key, value, expected) in [
            ("LockedHint", true, Err(interrupted())),
            ("Active", false, Err(interrupted())),
            ("IdleHint", true, Ok(())),
        ] {
            let mut props = PropMap::new();
            props.insert(key.into(), Variant(Box::new(value)));
            let message = signal("org.freedesktop.DBus.Properties", "PropertiesChanged").append3(
                SESSION,
                props,
                Vec::<String>::new(),
            );
            assert_eq!(check_signal(&message), expected);
        }
    }
}
