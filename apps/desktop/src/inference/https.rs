//! S02 · échange HTTPS réel, par ureq et rustls (aws-lc-rs, échange de clés hybride post-quantique).
//!
//! Contrat de [`Exchange`] : une requête, aucune redirection suivie, aucun mandataire lu dans
//! l'environnement, réponse lue au plus jusqu'à `MAX_RESPONSE_BYTES + 1` octets pour que le
//! décodage la refuse. ureq masque l'en-tête d'autorisation dans ses propres traces, et
//! l'application n'installe aucun enregistreur `log`.

use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

use ureq::http::HeaderValue;
use ureq::http::header::{AUTHORIZATION, CONTENT_TYPE};
use ureq::tls::{Certificate, RootCerts, TlsConfig, TlsProvider};

use super::MAX_RESPONSE_BYTES;
use super::client::{Exchange, ExchangeError, HttpRequest, HttpResponse};

/// Autorités de certification acceptées.
pub enum Roots {
    /// Racines Mozilla intégrées (webpki-roots), indépendantes du système.
    Mozilla,
    /// Certificats DER fournis, pour un serveur de test local.
    Specific(Vec<Vec<u8>>),
}

pub struct HttpsExchange {
    agent: ureq::Agent,
}

impl HttpsExchange {
    /// `timeout` borne l'échange entier, connexion et lecture comprises.
    pub fn new(roots: Roots, timeout: Duration) -> Self {
        let roots = match roots {
            Roots::Mozilla => RootCerts::WebPki,
            Roots::Specific(der) => RootCerts::Specific(Arc::new(
                der.iter()
                    .map(|cert| Certificate::from_der(cert).to_owned())
                    .collect(),
            )),
        };
        let tls = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .root_certs(roots)
            .build();
        let config = ureq::Agent::config_builder()
            .tls_config(tls)
            .https_only(true)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .save_redirect_history(false)
            .http_status_as_error(false)
            .proxy(None)
            .timeout_global(Some(timeout))
            .build();
        Self {
            agent: ureq::Agent::new_with_config(config),
        }
    }
}

impl Exchange for HttpsExchange {
    /// Le journal reçoit le statut, la durée et les tailles. Ni adresse, ni clé, ni corps.
    fn post(&self, request: &HttpRequest<'_>) -> Result<HttpResponse, ExchangeError> {
        let start = std::time::Instant::now();
        let result = self.send(request);
        let sent = ("octets_envoyes", request.body.len().into());
        let took = ("duree", start.elapsed().into());
        match &result {
            Ok(r) => crate::log::info(
                "ia_externe.reponse",
                &[
                    ("statut", r.status.into()),
                    took,
                    sent,
                    ("octets_recus", r.body.len().into()),
                ],
            ),
            Err(e) => crate::log::warn(
                "ia_externe.echec",
                &[
                    took,
                    sent,
                    ("envoye", (*e != ExchangeError::NotSent).into()),
                ],
            ),
        }
        result
    }
}

impl HttpsExchange {
    fn send(&self, request: &HttpRequest<'_>) -> Result<HttpResponse, ExchangeError> {
        let mut bearer = b"Bearer ".to_vec();
        bearer.extend_from_slice(request.authorization.expose());
        let header = HeaderValue::from_bytes(&bearer);
        bearer.fill(0);
        // Clé non représentable dans un en-tête : rien ne part.
        let mut header = header.map_err(|_| ExchangeError::NotSent)?;
        header.set_sensitive(true);
        let mut response = self
            .agent
            .post(request.url)
            .header(AUTHORIZATION, header)
            .header(CONTENT_TYPE, "application/json")
            .send(&request.body[..])
            .map_err(classify)?;
        let status = response.status().as_u16();
        let retry_after_s = response
            .headers()
            .get("Retry-After")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| super::retry::seconds(s, std::time::SystemTime::now()));
        let mut body = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(MAX_RESPONSE_BYTES as u64 + 1)
            .read_to_end(&mut body)
            .map_err(|_| ExchangeError::Interrupted)?;
        Ok(HttpResponse {
            retry_after_s,
            status,
            body,
            // Aucun fournisseur choisi : l'en-tête de consommation sera lu en S05.
            usage_micro_euros: None,
        })
    }
}

/// Une erreur avant l'établissement de TLS garantit que rien n'est parti. Toute autre erreur
/// est traitée comme une réponse perdue après un envoi possible.
fn classify(error: ureq::Error) -> ExchangeError {
    use ureq::Error::*;
    match error {
        HostNotFound
        | ConnectionFailed
        | Tls(_)
        | Rustls(_)
        | RequireHttpsOnly(_)
        | TlsRequired
        | BadUri(_)
        | Http(_)
        | InvalidProxyUrl
        | ConnectProxyFailed(_) => ExchangeError::NotSent,
        Io(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => ExchangeError::NotSent,
        // ureq enveloppe les erreurs rustls dans une erreur d'entrée-sortie. Seules celles de la
        // poignée de main, avant tout octet applicatif, garantissent que rien n'est parti.
        Io(e)
            if e.get_ref()
                .and_then(|inner| inner.downcast_ref::<rustls::Error>())
                .is_some_and(|tls| {
                    matches!(
                        tls,
                        rustls::Error::InvalidCertificate(_)
                            | rustls::Error::NoCertificatesPresented
                            | rustls::Error::UnsupportedNameType
                            | rustls::Error::PeerIncompatible(_)
                            | rustls::Error::InvalidCertRevocationList(_)
                    )
                }) =>
        {
            ExchangeError::NotSent
        }
        _ => ExchangeError::Interrupted,
    }
}
