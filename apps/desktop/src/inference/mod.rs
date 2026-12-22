//! Adaptateur de synthèse : décodage borné d'une réponse et transports. Le moteur local (S05)
//! tourne sur le poste. La voie distante compatible OpenAI est réglée par l'utilisateur et ne
//! s'ouvre qu'après son consentement (ADR 005). Le client HTTPS et le trousseau viennent de S02.

mod client;
mod context;
pub use context::Source;
mod https;
mod keyring;
mod local;
mod openai;
mod preview;
mod response;
mod retry;
mod transport;

pub use client::{
    Budget, BudgetError, Client, Exchange, ExchangeError, HttpRequest, HttpResponse, Ledger,
    MemorySecrets, Received, RecordingExchange, ReplaceSecret, Reservation, Secret, SecretError,
    SecretStore, destination_allowed, wire_body,
};
pub use https::{HttpsExchange, Roots};
pub use keyring::KeyringSecrets;
pub mod model;
mod relevant;
pub mod report;
pub use local::{
    Answer, Assistant, CatchUp, CatchUpPoint, LOCAL_DESTINATION, LocalConfig, LocalTransport,
    Speed, local_place, measure_speed,
};
pub(crate) use openai::preview_windows;
pub use openai::{
    RemoteConfig, RemoteTransport, TokenGauge, catchup_instruction, chat_body, chat_reply, estimate,
};
pub use preview::{Preview, Simulation};
pub use relevant::{QUESTION_PASSAGES, relevant_passages};
pub use response::{MAX_RESPONSE_BYTES, ParseError, parse_response};
pub(crate) use transport::generate;
pub use transport::{
    GenerationError, Progress, SimulatedTransport, Stop, SynthesisRequest, Transport,
    TransportError,
};
