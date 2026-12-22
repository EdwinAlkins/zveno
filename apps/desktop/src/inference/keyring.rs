//! S02 · lecture de la clé dans le trousseau Secret Service (GNOME Keyring, KWallet…).
//!
//! Si le trousseau est verrouillé, le service peut demander à la personne de le déverrouiller.
//! Un refus ou l'absence de service donne [`SecretError::Locked`]. Les erreurs de keyring-core
//! ne sont jamais propagées : certaines recopient le secret (`BadEncoding`).

use std::sync::Arc;

use keyring_core::{CredentialStore, Entry, Error};

use super::client::{Secret, SecretError, SecretStore};

/// Nom de l'application dans le trousseau.
const SERVICE: &str = "zveno";

pub struct KeyringSecrets {
    entry: Entry,
    /// Entrée de l'ancien nom de l'application, déplacée à la première lecture réussie.
    former: Option<Entry>,
}

impl KeyringSecrets {
    /// `service` et `account` identifient l'entrée, par exemple l'application et le fournisseur.
    pub fn open(service: &str, account: &str) -> Result<Self, SecretError> {
        let store: Arc<CredentialStore> =
            dbus_secret_service_keyring_store::Store::new().map_err(classify)?;
        let entry = Entry::new_in_store(&store, service, account).map_err(classify)?;
        Ok(Self {
            entry,
            former: None,
        })
    }

    /// Secret de l'application, y compris s'il a été rangé sous son ancien nom.
    pub fn app(account: &str) -> Result<Self, SecretError> {
        Self::open_renamed(SERVICE, crate::former_name::FORMER, account)
    }

    pub fn open_renamed(service: &str, former: &str, account: &str) -> Result<Self, SecretError> {
        Ok(Self {
            former: Some(Self::open(former, account)?.entry),
            ..Self::open(service, account)?
        })
    }

    /// Enregistre ou remplace la clé. Réservé au réglage explicite par la personne.
    pub fn save(&self, secret: &Secret) -> Result<(), SecretError> {
        self.entry.set_secret(secret.expose()).map_err(classify)?;
        // Le nouveau secret prime à la lecture : un reste sous l'ancien nom est sans effet.
        if let Some(former) = &self.former {
            let _ = former.delete_credential();
        }
        Ok(())
    }

    pub fn delete(&self) -> Result<(), SecretError> {
        // L'ancienne entrée d'abord : un échec ne doit pas la faire réapparaître ensuite.
        for entry in self.former.iter().chain([&self.entry]) {
            match entry.delete_credential() {
                Ok(()) | Err(Error::NoEntry) => {}
                Err(error) => return Err(classify(error)),
            }
        }
        Ok(())
    }
}

impl super::client::ReplaceSecret for KeyringSecrets {
    fn replace(&mut self, secret: Secret) -> Result<(), SecretError> {
        self.save(&secret)
    }
}

impl SecretStore for KeyringSecrets {
    fn read(&self) -> Result<Secret, SecretError> {
        match (self.entry.get_secret(), &self.former) {
            (Err(Error::NoEntry), Some(former)) => {
                let secret = former.get_secret().map(Secret::new).map_err(classify)?;
                // Un déplacement manqué n'empêche pas la lecture ; il sera retenté.
                let _ = self.save(&secret);
                Ok(secret)
            }
            (result, _) => result.map(Secret::new).map_err(classify),
        }
    }
}

fn classify(error: Error) -> SecretError {
    match error {
        Error::NoEntry => SecretError::Missing,
        // Verrouillé, refusé, service absent ou en panne : aucune clé lisible.
        _ => SecretError::Locked,
    }
}
