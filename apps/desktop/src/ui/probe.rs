//! Accès réservés aux essais (`tests/`) et aux captures d'écran (`examples/vues.rs`).
//!
//! Ils pilotent ou observent l'interface sans clic ni clavier. Ils ne font rien que
//! l'utilisateur ne puisse faire lui-même et n'ouvrent aucun périphérique. Regroupés ici et
//! masqués de la documentation pour ne pas alourdir l'interface publique de `Carnet`.
use super::Carnet;
use super::settings::SettingsTab;

#[doc(hidden)]
impl Carnet {
    /// Pose une question sur la réunion ouverte, comme tapée puis validée.
    pub fn probe_ask_meeting(&mut self, question: &str) {
        self.ask_meeting(question);
    }

    /// Rattrapage ou question en cours de calcul.
    pub fn probe_assistant_busy(&self) -> bool {
        self.assistant_busy()
    }

    /// Barre centrale ouverte.
    pub fn probe_command_bar_open(&self) -> bool {
        self.command_bar_open()
    }

    /// Saisie dans la barre centrale.
    pub fn probe_type_in_command_bar(&mut self, text: &str) {
        self.type_in_command_bar(text);
    }

    /// Largeur du panneau du verbatim à la dernière image (0 s'il est fermé).
    pub fn probe_transcript_width(&self) -> f32 {
        self.transcript_width()
    }

    /// Branche un moteur local sans passer par l'environnement. Le moteur n'est lancé qu'à
    /// la première question : un chemin fictif suffit pour afficher les commandes.
    pub fn probe_local_engine(&mut self, config: crate::inference::LocalConfig) {
        self.local = Some(std::sync::Arc::new(crate::inference::LocalTransport::new(
            config,
        )));
    }

    /// Rubrique affichée dans les Réglages.
    pub fn probe_settings_tab(&self) -> SettingsTab {
        self.settings_tab()
    }
}
