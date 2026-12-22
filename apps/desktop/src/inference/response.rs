//! Décodage d'une réponse de synthèse en objets bruts, validés ensuite par le cœur.
//!
//! Format attendu, sans champ supplémentaire :
//!
//! ```json
//! {"propositions": [{"type": "decision", "texte": "…",
//!   "preuves": [{"source": "S45", "revision": 1, "extrait": "…"}],
//!   "responsable": null, "echeance": null}]}
//! ```

use carnet_core::synthesis::{RawEvidence, RawItem};
use serde::Deserialize;

/// Taille maximale lue avant tout décodage.
pub const MAX_RESPONSE_BYTES: usize = 64 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum ParseError {
    TooLarge(usize),
    /// JSON invalide, champ inconnu, doublon ou type inattendu. Le message ne recopie pas le contenu.
    Malformed {
        line: usize,
        column: usize,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Response {
    propositions: Vec<Item>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    #[serde(rename = "type")]
    kind: String,
    texte: String,
    preuves: Vec<Preuve>,
    #[serde(default)]
    responsable: Option<String>,
    #[serde(default)]
    echeance: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preuve {
    source: String,
    revision: u64,
    extrait: String,
}

pub fn parse_response(bytes: &[u8]) -> Result<Vec<RawItem>, ParseError> {
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err(ParseError::TooLarge(bytes.len()));
    }
    let response: Response =
        serde_json::from_slice(bytes).map_err(|err| ParseError::Malformed {
            line: err.line(),
            column: err.column(),
        })?;
    Ok(response
        .propositions
        .into_iter()
        .map(|item| RawItem {
            kind: item.kind,
            text: item.texte,
            evidence: item
                .preuves
                .into_iter()
                .map(|p| RawEvidence {
                    source: p.source,
                    revision: p.revision,
                    quote: p.extrait,
                })
                .collect(),
            owner: item.responsable,
            due: item.echeance,
        })
        .collect())
}
