//! Transport de synthèse. Seul un double local existe tant que S05 n'est pas autorisée.
//!
//! Une génération est une tentative unique : aucune file, aucune relance. Le retour du réseau
//! ne déclenche rien (ADR 005, parcours P06).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use carnet_core::synthesis::RawItem;

use super::{ParseError, parse_response};

/// Texte exact préparé pour l'envoi, tel qu'il a été montré avant confirmation.
#[derive(Clone)]
pub struct SynthesisRequest {
    pub body: String,
    pub destination: String,
    pub model: String,
    /// Montant réservé sur le budget avant l'envoi : l'estimation montrée dans l'aperçu.
    pub reserve_micro_euros: u128,
    /// Sources de la sélection approuvée. Le corps d'aperçu ne sert jamais de protocole de lecture.
    pub sources: Vec<super::Source>,
    /// Fenêtres traitées, lues par l'interface pendant la synthèse.
    pub progress: Progress,
}

/// Avancement d'une synthèse découpée en fenêtres : traitées et total.
#[derive(Clone, Debug, Default)]
pub struct Progress {
    pub(crate) counts: Arc<(AtomicU32, AtomicU32)>,
    pub(crate) stop: Stop,
}

/// Un signal par lecture autorisée. Le retrait est définitif, même après un nouvel accord.
#[derive(Clone, Debug, Default)]
pub struct Stop(pub(crate) Arc<AtomicBool>);

impl Stop {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
    pub(crate) fn check(&self) -> Result<(), TransportError> {
        if self.cancelled() {
            Err(TransportError::Interrupted)
        } else {
            Ok(())
        }
    }
}

impl Progress {
    pub fn start(&self, total: usize) {
        self.counts
            .1
            .store(total.min(u32::MAX as usize) as u32, Ordering::SeqCst);
        self.counts.0.store(0, Ordering::SeqCst);
    }

    pub fn step(&self) {
        self.counts.0.fetch_add(1, Ordering::SeqCst);
    }

    /// `(traitées, total)`, total nul tant que le découpage n'est pas fait.
    pub fn get(&self) -> (u32, u32) {
        (
            self.counts.0.load(Ordering::SeqCst),
            self.counts.1.load(Ordering::SeqCst),
        )
    }
}

/// Aucune variante ne recopie le corps, la clé ou la réponse.
#[derive(Debug, PartialEq, Eq)]
pub enum TransportError {
    Context,
    InvalidResponse,
    /// Pas de réseau ou destinataire injoignable : rien n'a été transmis.
    Offline,
    /// Destination hors liste, non HTTPS, avec port ou identifiant : rien n'a été transmis.
    DestinationNotAllowed,
    /// Trousseau verrouillé ou clé absente : rien n'a été transmis.
    SecretUnavailable(crate::inference::SecretError),
    /// Plafond atteint, réservations en cours comprises : rien n'a été transmis.
    BudgetExceeded {
        requested: u128,
        available: u128,
    },
    /// Requête peut-être transmise, réponse perdue. Aucune relance.
    Interrupted,
    /// Redirection reçue et non suivie.
    Redirected,
    /// Statut HTTP inattendu. Le corps de la réponse est ignoré.
    Status(u16),
    RateLimited {
        retry_after_s: Option<u64>,
    },
    /// Moteur local absent, arrêté ou hors délai. Rien n'a quitté le poste.
    Engine,
    /// Limite de tokens du mois insuffisante pour l'estimation : rien n'a été transmis.
    TokenLimit {
        requested: u64,
        available: u64,
    },
}

pub trait Transport {
    fn send(&self, request: &SynthesisRequest) -> Result<Vec<u8>, TransportError>;
}

#[derive(Debug, PartialEq, Eq)]
pub enum GenerationError {
    AlreadyRunning,
    SelectionUnavailable,
    InvalidProfile,
    PreviewExpired,
    SplitRequired,
    Storage,
    Transport(TransportError),
    Response(ParseError),
}

/// Une tentative, sans relance. L'appelant décide de toute nouvelle génération.
pub fn generate(
    transport: &dyn Transport,
    request: &SynthesisRequest,
) -> Result<Vec<RawItem>, GenerationError> {
    request
        .progress
        .stop
        .check()
        .map_err(GenerationError::Transport)?;
    let bytes = transport
        .send(request)
        .map_err(GenerationError::Transport)?;
    parse_response(&bytes).map_err(GenerationError::Response)
}

/// Double local : réponse fixe, coupure simulée, journal des corps reçus en ligne.
pub struct SimulatedTransport {
    online: AtomicBool,
    attempts: AtomicUsize,
    received: Mutex<Vec<SynthesisRequest>>,
    response: Vec<u8>,
}

impl SimulatedTransport {
    pub fn new(response: impl Into<Vec<u8>>) -> Self {
        Self {
            online: AtomicBool::new(true),
            attempts: AtomicUsize::new(0),
            received: Mutex::new(Vec::new()),
            response: response.into(),
        }
    }

    pub fn set_online(&self, online: bool) {
        self.online.store(online, Ordering::SeqCst);
    }

    /// Tentatives d'envoi, réseau coupé compris.
    pub fn attempts(&self) -> usize {
        self.attempts.load(Ordering::SeqCst)
    }

    /// Corps effectivement reçus par le double, réseau disponible.
    pub fn received(&self) -> Vec<String> {
        self.received
            .lock()
            .expect("journal du double")
            .iter()
            .map(|r| r.body.clone())
            .collect()
    }

    pub fn requests(&self) -> Vec<SynthesisRequest> {
        self.received.lock().expect("journal du double").clone()
    }
}

impl Transport for SimulatedTransport {
    fn send(&self, request: &SynthesisRequest) -> Result<Vec<u8>, TransportError> {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        if !self.online.load(Ordering::SeqCst) {
            return Err(TransportError::Offline);
        }
        self.received
            .lock()
            .expect("journal du double")
            .push(request.clone());
        Ok(self.response.clone())
    }
}
