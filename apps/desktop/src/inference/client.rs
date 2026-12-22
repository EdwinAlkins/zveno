//! S02 · client de synthèse isolé : destinations bornées, redirections refusées, secret hors
//! de la base et des traces, budget réservé avant envoi.
//!
//! Le client parle à un [`Exchange`] et lit la clé dans un [`SecretStore`]. Adaptateurs réels :
//! [`super::HttpsExchange`] et [`super::KeyringSecrets`]. Doubles en mémoire ci-dessous.
//! Contrat d'un échange : ne jamais suivre une redirection, ne rien journaliser du corps ni de
//! l'en-tête d'autorisation.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use serde::Serialize;

use super::transport::{SynthesisRequest, Transport, TransportError};

/// Clé d'accès. Jamais affichée, effacée de la mémoire à la libération (au mieux : les copies
/// faites par l'allocateur ou le système ne sont pas couvertes).
pub struct Secret(Vec<u8>);

impl Secret {
    pub fn new(value: impl Into<Vec<u8>>) -> Self {
        Self(value.into())
    }

    /// Réservé à l'adaptateur HTTPS, pour l'en-tête d'autorisation.
    pub fn expose(&self) -> &[u8] {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(masqué)")
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        self.0.fill(0);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecretError {
    /// Trousseau verrouillé ou indisponible : rien n'est envoyé.
    Locked,
    /// Aucune clé enregistrée pour ce fournisseur.
    Missing,
}

pub trait ReplaceSecret {
    fn replace(&mut self, secret: Secret) -> Result<(), SecretError>;
}

pub trait SecretStore {
    fn read(&self) -> Result<Secret, SecretError>;
}

/// Trousseau en mémoire pour les tests et la démonstration.
pub struct MemorySecrets {
    value: Option<Vec<u8>>,
    locked: AtomicBool,
}

impl MemorySecrets {
    pub fn new(value: Option<&str>) -> Self {
        Self {
            value: value.map(|v| v.as_bytes().to_vec()),
            locked: AtomicBool::new(false),
        }
    }

    pub fn set_locked(&self, locked: bool) {
        self.locked.store(locked, Ordering::SeqCst);
    }
}

impl ReplaceSecret for MemorySecrets {
    fn replace(&mut self, secret: Secret) -> Result<(), SecretError> {
        if self.locked.load(Ordering::SeqCst) {
            return Err(SecretError::Locked);
        }
        if let Some(old) = &mut self.value {
            old.fill(0);
        }
        self.value = Some(secret.expose().to_vec());
        Ok(())
    }
}

impl SecretStore for MemorySecrets {
    fn read(&self) -> Result<Secret, SecretError> {
        if self.locked.load(Ordering::SeqCst) {
            return Err(SecretError::Locked);
        }
        self.value
            .as_ref()
            .map(|v| Secret::new(v.clone()))
            .ok_or(SecretError::Missing)
    }
}

/// Budget en micro-euros, partagé entre les appels. Une réservation est prise avant l'envoi et
/// rapprochée après. Les appels concurrents ne peuvent pas dépasser le plafond ensemble.
pub struct Budget {
    ceiling: u128,
    state: Mutex<Ledger>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ledger {
    pub reserved: u128,
    pub spent: u128,
}

#[derive(Debug, PartialEq, Eq)]
pub enum BudgetError {
    Exceeded { requested: u128, available: u128 },
}

impl Budget {
    pub fn new(ceiling_micro_euros: u128) -> Self {
        Self {
            ceiling: ceiling_micro_euros,
            state: Mutex::new(Ledger::default()),
        }
    }

    pub fn ledger(&self) -> Ledger {
        *crate::sync::lock(&self.state)
    }

    pub fn reserve(&self, amount: u128) -> Result<Reservation<'_>, BudgetError> {
        let mut ledger = crate::sync::lock(&self.state);
        let available = self
            .ceiling
            .saturating_sub(ledger.reserved.saturating_add(ledger.spent));
        if amount > available {
            return Err(BudgetError::Exceeded {
                requested: amount,
                available,
            });
        }
        ledger.reserved += amount;
        Ok(Reservation {
            budget: self,
            amount,
            settled: false,
        })
    }
}

/// Libérée sans frais si elle est abandonnée : à n'utiliser que si rien n'a été transmis.
pub struct Reservation<'a> {
    budget: &'a Budget,
    amount: u128,
    settled: bool,
}

impl Reservation<'_> {
    /// Impute la consommation déclarée par le fournisseur, sinon la réservation entière.
    pub fn settle(mut self, actual: Option<u128>) {
        let mut ledger = crate::sync::lock(&self.budget.state);
        ledger.reserved -= self.amount;
        ledger.spent = ledger.spent.saturating_add(actual.unwrap_or(self.amount));
        self.settled = true;
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        if !self.settled
            && let Ok(mut ledger) = self.budget.state.lock()
        {
            ledger.reserved -= self.amount;
        }
    }
}

/// Requête HTTP prête à partir. Sans Debug : le corps et la clé ne doivent pas être tracés.
pub struct HttpRequest<'a> {
    pub url: &'a str,
    pub authorization: &'a Secret,
    pub body: Vec<u8>,
}

pub struct HttpResponse {
    pub retry_after_s: Option<u64>,
    pub status: u16,
    pub body: Vec<u8>,
    /// Consommation facturée annoncée par le fournisseur, si elle est disponible.
    pub usage_micro_euros: Option<u128>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExchangeError {
    /// Connexion impossible : la requête n'est pas partie.
    NotSent,
    /// Requête peut-être transmise, réponse perdue : la réservation est imputée.
    Interrupted,
}

/// Échange HTTP unique. Ne suit aucune redirection et ne journalise ni corps ni en-têtes.
pub trait Exchange {
    fn post(&self, request: &HttpRequest<'_>) -> Result<HttpResponse, ExchangeError>;
}

/// Corps sérialisé F09 : le modèle et le texte exact montré dans l'aperçu, rien d'autre.
#[derive(Serialize)]
struct WireBody<'a> {
    modele: &'a str,
    texte: &'a str,
}

pub fn wire_body(request: &SynthesisRequest) -> Vec<u8> {
    serde_json::to_vec(&WireBody {
        modele: &request.model,
        texte: &request.body,
    })
    .expect("sérialisation de chaînes")
}

/// Vérifie qu'une destination est en HTTPS, sur un hôte permis, sans identifiant. Un port n'est
/// accepté que s'il figure tel quel dans la liste (`localhost:8443` pour un serveur de test).
pub fn destination_allowed(url: &str, allowed_hosts: &[String]) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty()
        || !authority
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'))
        || rest.contains(['\\', '@'])
        || url.chars().any(char::is_control)
    {
        return false;
    }
    allowed_hosts
        .iter()
        .any(|host| host.eq_ignore_ascii_case(authority))
}

/// Client gardé : l'ordre des contrôles garantit qu'aucun octet ne part si une condition manque.
pub struct Client<S, E> {
    allowed_hosts: Vec<String>,
    secrets: S,
    budget: Budget,
    exchange: E,
}

impl<S: ReplaceSecret, E> Client<S, E> {
    /// Réglage explicite après refus. Ne conserve ni requête ni permission de renvoi.
    pub fn replace_secret(&mut self, secret: Secret) -> Result<(), SecretError> {
        self.secrets.replace(secret)
    }
}

impl<S: SecretStore, E: Exchange> Client<S, E> {
    pub fn new(allowed_hosts: Vec<String>, secrets: S, budget: Budget, exchange: E) -> Self {
        Self {
            allowed_hosts,
            secrets,
            budget,
            exchange,
        }
    }

    pub fn budget(&self) -> &Budget {
        &self.budget
    }

    pub fn secrets(&self) -> &S {
        &self.secrets
    }

    pub fn exchange(&self) -> &E {
        &self.exchange
    }
}

impl<S: SecretStore, E: Exchange> Transport for Client<S, E> {
    fn send(&self, request: &SynthesisRequest) -> Result<Vec<u8>, TransportError> {
        if !destination_allowed(&request.destination, &self.allowed_hosts) {
            return Err(TransportError::DestinationNotAllowed);
        }
        let secret = self
            .secrets
            .read()
            .map_err(TransportError::SecretUnavailable)?;
        let reservation = self.budget.reserve(request.reserve_micro_euros).map_err(
            |BudgetError::Exceeded {
                 requested,
                 available,
             }| {
                TransportError::BudgetExceeded {
                    requested,
                    available,
                }
            },
        )?;
        let http = HttpRequest {
            url: &request.destination,
            authorization: &secret,
            body: wire_body(request),
        };
        let response = match self.exchange.post(&http) {
            Ok(response) => response,
            // La réservation est libérée à la sortie : rien n'a été transmis.
            Err(ExchangeError::NotSent) => return Err(TransportError::Offline),
            Err(ExchangeError::Interrupted) => {
                reservation.settle(None);
                return Err(TransportError::Interrupted);
            }
        };
        reservation.settle(response.usage_micro_euros);
        match response.status {
            200..=299 => Ok(response.body),
            300..=399 => Err(TransportError::Redirected),
            429 => Err(TransportError::RateLimited {
                retry_after_s: response.retry_after_s,
            }),
            status => Err(TransportError::Status(status)),
        }
    }
}

/// Serveur de test en mémoire : réponse fixe, délai optionnel, journal des requêtes reçues.
pub struct RecordingExchange {
    retry_after_s: Option<u64>,
    response: Result<(u16, Vec<u8>, Option<u128>), ExchangeError>,
    delay: Duration,
    calls: AtomicUsize,
    received: Mutex<Vec<Received>>,
}

/// Ce que le serveur de test a vu, pour l'inspection F09.
#[derive(Clone)]
pub struct Received {
    pub url: String,
    pub authorization: Vec<u8>,
    pub body: Vec<u8>,
}

impl RecordingExchange {
    pub fn new(status: u16, body: impl Into<Vec<u8>>, usage: Option<u128>) -> Self {
        Self {
            response: Ok((status, body.into(), usage)),
            retry_after_s: None,
            delay: Duration::ZERO,
            calls: AtomicUsize::new(0),
            received: Mutex::new(Vec::new()),
        }
    }

    pub fn failing(error: ExchangeError) -> Self {
        Self {
            response: Err(error),
            ..Self::new(0, Vec::new(), None)
        }
    }

    pub fn with_retry_after(mut self, seconds: u64) -> Self {
        self.retry_after_s = Some(seconds);
        self
    }

    pub fn with_delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    pub fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    pub fn received(&self) -> Vec<Received> {
        self.received.lock().expect("journal du serveur").clone()
    }
}

impl Exchange for RecordingExchange {
    fn post(&self, request: &HttpRequest<'_>) -> Result<HttpResponse, ExchangeError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(self.delay);
        let (status, body, usage) = self.response.clone()?;
        self.received
            .lock()
            .expect("journal du serveur")
            .push(Received {
                url: request.url.to_owned(),
                authorization: request.authorization.expose().to_vec(),
                body: request.body.clone(),
            });
        Ok(HttpResponse {
            retry_after_s: self.retry_after_s,
            status,
            body,
            usage_micro_euros: usage,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hosts() -> Vec<String> {
        vec!["api.permis.invalid".into(), "localhost:8443".into()]
    }

    #[test]
    fn destinations_hors_liste_refusees() {
        for url in [
            "https://api.permis.invalid/v1",
            "https://API.permis.invalid",
            "https://api.permis.invalid?x=1",
            "https://localhost:8443/v1",
        ] {
            assert!(destination_allowed(url, &hosts()), "{url}");
        }
        for url in [
            "http://api.permis.invalid/v1",
            "https://autre.invalid/v1",
            "https://api.permis.invalid.autre.invalid/",
            "https://api.permis.invalid@autre.invalid/",
            "https://jeton@api.permis.invalid/",
            "https://api.permis.invalid:8443/",
            "https://api.permis.invalid:443/",
            "https://localhost/v1",
            "https://localhost:8444/v1",
            "https://api.permis.invalid\\@autre.invalid/",
            "https://api.permis.invalid/\n",
            "https:///api.permis.invalid",
            "HTTPS://api.permis.invalid",
            "",
        ] {
            assert!(!destination_allowed(url, &hosts()), "{url:?}");
        }
    }

    #[test]
    fn reservation_abandonnee_liberee_et_rapprochement() {
        let budget = Budget::new(100);
        drop(budget.reserve(80).unwrap());
        assert_eq!(budget.ledger(), Ledger::default());
        budget.reserve(80).unwrap().settle(Some(30));
        assert_eq!(
            budget.ledger(),
            Ledger {
                reserved: 0,
                spent: 30
            }
        );
        assert_eq!(
            budget.reserve(71).err(),
            Some(BudgetError::Exceeded {
                requested: 71,
                available: 70
            })
        );
        budget.reserve(70).unwrap().settle(None);
        assert_eq!(budget.ledger().spent, 100);
    }

    #[test]
    fn secret_jamais_affiche() {
        let secret = Secret::new("cle-fictive-123");
        assert_eq!(format!("{secret:?}"), "Secret(masqué)");
    }
}
