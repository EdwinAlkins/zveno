//! Réglages HTTPS communs : agenda, téléchargement des modèles et fournisseur d'IA.
use ureq::Agent;
use ureq::config::ConfigBuilder;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::typestate::AgentScope;

/// Client rustls, HTTPS seul, sans mandataire lu dans l'environnement. Un statut d'erreur est
/// rendu comme une réponse. L'appelant fixe les redirections et les délais.
pub(crate) fn agent(
    roots: RootCerts,
    settings: impl FnOnce(ConfigBuilder<AgentScope>) -> ConfigBuilder<AgentScope>,
) -> Agent {
    let tls = TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .root_certs(roots)
        .build();
    let config = Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .http_status_as_error(false)
        .proxy(None);
    Agent::new_with_config(settings(config).build())
}
