//! Versions publiées, lues dans un petit fichier du site. Zveno annonce une nouvelle version,
//! il n'installe rien. La requête ne contient ni identifiant, ni version, ni détail du poste.
use std::io::Read;
use std::time::Duration;

use serde::Deserialize;

const URL: &str = "https://edwinalkins.github.io/zveno/versions.json";
const MAX_BYTES: u64 = 256 * 1024;

/// Commande du site. Écrite ici et jamais lue dans le fichier : un fichier altéré ne doit pas
/// pouvoir faire copier autre chose dans un terminal.
pub const COMMAND: &str = "wget -O zveno_amd64.deb https://github.com/EdwinAlkins/zveno/releases/latest/download/zveno_amd64.deb && sudo apt install ./zveno_amd64.deb";

/// Numéro X.Y.Z, comparé nombre par nombre.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(u32, u32, u32);

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.').map(|n| n.parse().ok());
        let version = Self(parts.next()??, parts.next()??, parts.next()??);
        parts.next().is_none().then_some(version)
    }

    pub fn installed() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).expect("version X.Y.Z")
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// Une version publiée et ses nouveautés, en Markdown et en anglais.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    pub notes: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateError {
    Network,
    Format,
}

impl UpdateError {
    pub fn code(self) -> &'static str {
        match self {
            Self::Network => "reseau",
            Self::Format => "format",
        }
    }
}

/// Installé par le paquet `.deb` : la commande `apt` a un sens.
pub fn packaged() -> bool {
    std::path::Path::new("/var/lib/dpkg/info/zveno.list").exists()
}

/// Lit la liste par HTTPS, sans suivre de redirection.
pub fn fetch() -> Result<Vec<Release>, UpdateError> {
    let agent = crate::web::agent(ureq::tls::RootCerts::WebPki, |config| {
        config
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(20)))
    });
    let mut response = agent.get(URL).call().map_err(|_| UpdateError::Network)?;
    if response.status().as_u16() != 200 {
        return Err(UpdateError::Network);
    }
    let mut body = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(MAX_BYTES)
        .read_to_end(&mut body)
        .map_err(|_| UpdateError::Network)?;
    parse(&body)
}

fn parse(body: &[u8]) -> Result<Vec<Release>, UpdateError> {
    #[derive(Deserialize)]
    struct File {
        versions: Vec<Row>,
    }
    #[derive(Deserialize)]
    struct Row {
        version: String,
        #[serde(default)]
        notes: String,
    }
    let file: File = serde_json::from_slice(body).map_err(|_| UpdateError::Format)?;
    Ok(file
        .versions
        .into_iter()
        .filter_map(|row| {
            Some(Release {
                version: Version::parse(&row.version)?,
                notes: row.notes,
            })
        })
        .collect())
}

/// Versions plus récentes que `installed`, la dernière d'abord.
pub fn newer(mut releases: Vec<Release>, installed: Version) -> Vec<Release> {
    releases.retain(|r| r.version > installed);
    releases.sort_by_key(|r| std::cmp::Reverse(r.version));
    releases
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_comparees_par_nombre_et_lignes_inconnues_ignorees() {
        let body = br#"{"latest":"0.1.10","versions":[
            {"version":"0.1.9","notes":"neuf","sha256":"x"},
            {"version":"0.1.10","notes":"dix"},
            {"version":"0.1.4"},
            {"version":"1.0; rm"}]}"#;
        let found = newer(parse(body).unwrap(), Version(0, 1, 4));
        let names: Vec<_> = found.iter().map(|r| r.version.to_string()).collect();
        assert_eq!(names, ["0.1.10", "0.1.9"]);
        assert_eq!(found[0].notes, "dix");
    }

    #[test]
    fn fichier_illisible_refuse() {
        assert_eq!(parse(b"<html>"), Err(UpdateError::Format));
        assert_eq!(Version::parse("1.2"), None);
        assert_eq!(Version::parse("1.2.3.4"), None);
    }
}
