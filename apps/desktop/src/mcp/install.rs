//! Réglages prêts à coller dans l'agent. Zveno ne modifie pas les fichiers d'une autre application.
use std::path::{Path, PathBuf};

use serde_json::json;

use super::COMMAND;
use crate::storage::Store;

/// Lanceur du paquet, stable d'une version à l'autre.
const LAUNCHER: &str = "/usr/bin/zveno";
const PACKAGED: &str = "/usr/lib/zveno/";

/// Agents décrits dans le guide, dans l'ordre d'affichage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agent {
    ClaudeCode,
    ClaudeDesktop,
    Codex,
    Hermes,
}

impl Agent {
    pub const ALL: [Self; 4] = [
        Self::ClaudeCode,
        Self::ClaudeDesktop,
        Self::Codex,
        Self::Hermes,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::ClaudeDesktop => "Claude Desktop",
            Self::Codex => "Codex",
            Self::Hermes => "Hermes",
        }
    }
}

/// Commande que l'agent doit lancer pour lire ce carnet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    program: String,
    args: Vec<String>,
}

impl Launch {
    /// `data_dir` n'est cité que s'il diffère de l'emplacement habituel. Un agent peut ne pas
    /// transmettre `XDG_DATA_HOME` : seul le dossier déduit de `HOME` se passe d'être cité.
    pub fn current(data_dir: Option<&Path>) -> Self {
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from(LAUNCHER));
        let dir = data_dir.map(Path::to_path_buf).or_else(Store::default_dir);
        let usual = std::env::var_os("HOME").map(|h| Path::new(&h).join(".local/share/zveno"));
        Self::new(&exe, dir.filter(|d| Some(d) != usual.as_ref()).as_deref())
    }

    fn new(exe: &Path, data_dir: Option<&Path>) -> Self {
        // Après une mise à jour, l'exécutable en cours porte la mention « (deleted) ».
        let program = if exe.starts_with(PACKAGED) {
            LAUNCHER.into()
        } else {
            exe.to_string_lossy().into_owned()
        };
        let mut args = vec![COMMAND.to_owned()];
        if let Some(dir) = data_dir {
            let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.into());
            args.extend(["--dossier".into(), dir.to_string_lossy().into_owned()]);
        }
        Self { program, args }
    }

    /// Texte à coller : une commande de terminal, ou le fichier de réglage de Claude Desktop.
    pub fn text(&self, agent: Agent) -> String {
        let program = quoted(&self.program);
        let args: Vec<_> = self.args.iter().map(|a| quoted(a)).collect();
        let args = args.join(" ");
        match agent {
            Agent::ClaudeCode => format!("claude mcp add --scope user zveno -- {program} {args}"),
            Agent::ClaudeDesktop => self.claude_desktop(),
            Agent::Codex => format!("codex mcp add zveno -- {program} {args}"),
            // `--args` prend tout ce qui suit : toujours en dernier.
            Agent::Hermes => format!("hermes mcp add zveno --command {program} --args {args}"),
        }
    }

    /// Contenu de `claude_desktop_config.json` pour Claude Desktop.
    fn claude_desktop(&self) -> String {
        let config = json!({"mcpServers": {"zveno": {
            "command": self.program,
            "args": self.args,
        }}});
        format!("{config:#}")
    }
}

fn quoted(word: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "/._-@+:".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        word.into()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commandes_pour_le_paquet_et_un_dossier_a_part() {
        let packaged = Launch::new(Path::new("/usr/lib/zveno/zveno (deleted)"), None);
        assert_eq!(
            packaged.text(Agent::ClaudeCode),
            "claude mcp add --scope user zveno -- /usr/bin/zveno mcp"
        );
        assert_eq!(
            packaged.text(Agent::Codex),
            "codex mcp add zveno -- /usr/bin/zveno mcp"
        );
        assert_eq!(
            packaged.text(Agent::Hermes),
            "hermes mcp add zveno --command /usr/bin/zveno --args mcp"
        );
        let config: serde_json::Value =
            serde_json::from_str(&packaged.text(Agent::ClaudeDesktop)).unwrap();
        assert_eq!(
            config["mcpServers"]["zveno"],
            json!({"command": "/usr/bin/zveno", "args": ["mcp"]})
        );
        let other = Launch::new(Path::new("/opt/l'essai/zveno"), Some(Path::new("/tmp/a b")));
        assert_eq!(
            other.text(Agent::ClaudeCode),
            r"claude mcp add --scope user zveno -- '/opt/l'\''essai/zveno' mcp --dossier '/tmp/a b'"
        );
    }
}
