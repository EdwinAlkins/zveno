//! Fournisseur externe (API compatible OpenAI) : formulaire des Réglages, clé au trousseau,
//! consentement, jauge de tokens du mois et construction des transports distants.
//! Rien ne part sans consentement enregistré ni confirmation de l'aperçu (ADR 005).
use super::{Carnet, Request};
use carnet_core::{t, tf};
use eframe::egui;

/// Réglages de la voie distante en cours de saisie. La clé n'est gardée que jusqu'au clic.
#[derive(Default)]
pub(super) struct RemoteForm {
    pub(super) asked: bool,
    pub(super) loaded: bool,
    pub(super) saved: Option<crate::storage::RemoteSettings>,
    pub(super) base_url: String,
    pub(super) model: String,
    pub(super) key: String,
    pub(super) monthly_tokens: u64,
    pub(super) consent: bool,
    pub(super) used: u64,
    pub(super) balance: crate::storage::TokenBalance,
    pub(super) status: Option<String>,
}

/// Choix rapides de la limite mensuelle, en tokens.
const LIMITS: [u64; 3] = [500_000, 1_000_000, 5_000_000];

fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('\u{202f}');
        }
        out.push(c);
    }
    out
}

/// « 1 500 000 », espaces fines comprises.
fn parse_tokens(text: &str) -> Option<f64> {
    let digits: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    digits.parse::<u64>().ok().map(|n| n as f64)
}

fn short(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{} M", n / 1_000_000)
    } else {
        format!("{} k", n / 1000)
    }
}

/// Un nombre à saisir garde l'aspect d'un champ, comme ses voisins.
fn field(ui: &mut egui::Ui, number: egui::DragValue<'_>) {
    ui.scope(|ui| {
        ui.visuals_mut().widgets.inactive.weak_bg_fill = ui.visuals().extreme_bg_color;
        ui.add_sized([110., ui.spacing().interact_size.y], number);
    });
}

/// Transport distant construit par l'écrivain à la confirmation, avec la jauge du mois.
pub(super) fn remote_transport(
    config: crate::inference::RemoteConfig,
    gauge: std::sync::Arc<crate::inference::TokenGauge>,
) -> std::sync::Arc<dyn crate::inference::Transport + Send + Sync> {
    use crate::inference::{HttpsExchange, KeyringSecrets, RemoteTransport, Roots};
    let exchange = HttpsExchange::new(Roots::Mozilla, std::time::Duration::from_secs(180));
    match KeyringSecrets::app(crate::storage::KEY_ACCOUNT) {
        Ok(secrets) => std::sync::Arc::new(RemoteTransport::new(config, secrets, exchange, gauge)),
        Err(error) => std::sync::Arc::new(Refused(error)),
    }
}

/// L01 et L02 · Fournisseur réglé et consenti, avec les tokens restant ce mois-ci.
pub(super) fn remote_assistant(
    config: crate::inference::RemoteConfig,
    gauge: std::sync::Arc<crate::inference::TokenGauge>,
) -> Option<std::sync::Arc<dyn crate::inference::Assistant + Send + Sync>> {
    use crate::inference::{HttpsExchange, KeyringSecrets, RemoteTransport, Roots};
    let secrets = KeyringSecrets::app(crate::storage::KEY_ACCOUNT).ok()?;
    let exchange = HttpsExchange::new(Roots::Mozilla, std::time::Duration::from_secs(120));
    Some(std::sync::Arc::new(RemoteTransport::new(
        config, secrets, exchange, gauge,
    )))
}

impl Carnet {
    /// Réglages du fournisseur lus une fois, pour proposer la voie distante.
    pub(super) fn load_remote(&mut self) {
        if !self.reading.remote.loaded && !self.reading.remote.asked {
            self.reading.remote.asked = true;
            if let Err(e) = self.send(Request::ReadRemote) {
                self.reading.remote.status = Some(e);
            }
        }
    }

    pub(super) fn refresh_usage(&mut self) {
        if self.reading.remote.saved.is_some()
            && let Err(e) = self.send(Request::ReadBalance)
        {
            self.reading.remote.status = Some(e);
        }
    }

    /// Fournisseur prêt : réglages consentis et tokens déjà consommés ce mois-ci.
    pub(super) fn remote_ready(&self) -> Option<(crate::storage::RemoteSettings, u64)> {
        let form = &self.reading.remote;
        let saved = form.saved.clone()?;
        (saved.consent && saved.config.endpoint().is_some()).then_some((saved, form.used))
    }
}

/// Trousseau indisponible : rien ne part.
struct Refused(crate::inference::SecretError);

impl crate::inference::Transport for Refused {
    fn send(
        &self,
        _: &crate::inference::SynthesisRequest,
    ) -> Result<Vec<u8>, crate::inference::TransportError> {
        Err(crate::inference::TransportError::SecretUnavailable(self.0))
    }
}

impl Carnet {
    pub(super) fn remote_received(
        &mut self,
        result: Result<(Option<crate::storage::RemoteSettings>, u64), String>,
    ) {
        match result {
            Ok((settings, used)) => {
                let form = &mut self.reading.remote;
                form.loaded = true;
                form.used = used;
                if let Some(s) = &settings {
                    form.base_url = s.config.base_url.clone();
                    form.model = s.config.model.clone();
                    form.monthly_tokens = s.monthly_tokens;
                    form.consent = s.consent;
                }
                form.saved = settings;
                form.status = None;
                self.refresh_usage();
            }
            Err(e) => self.reading.remote.status = Some(e),
        }
    }

    pub(super) fn key_saved(&mut self, result: Result<(), String>) {
        self.reading.remote.status = Some(match result {
            Ok(()) => t!(
                "Clé rangée dans le trousseau du système.",
                "Key stored in the system keyring."
            )
            .into(),
            Err(e) => e,
        });
    }

    /// Préparer, confirmer ou refuser l'aperçu de synthèse. Rien ne démarre sans le bouton
    /// « Lancer », et le texte exact reste visible jusque-là. La voie distante n'apparaît
    /// qu'une fois réglée et consentie (ADR 005).
    /// E01 · Rubrique « Assistant IA » des Réglages : le formulaire du fournisseur externe.
    pub(super) fn remote_settings(&mut self, ui: &mut egui::Ui) {
        self.load_remote();
        super::theme::section(
            ui,
            t!("Fournisseur externe", "External provider"),
            t!(
                "Facultatif. Adresse, modèle et clé d'une API compatible OpenAI. Rien ne part sans la case de consentement ni sans confirmation de l'aperçu.",
                "Optional. Address, model and key of an OpenAI-compatible API. Nothing is sent without the consent box and your confirmation of the preview."
            ),
        );
        ui.add_space(6.);
        if ui
            .small_button(t!("Actualiser la consommation", "Refresh usage"))
            .clicked()
        {
            self.refresh_usage();
        }
        if let Some(request) = self.remote_form(ui)
            && let Err(e) = self.send(request)
        {
            self.reading.remote.status = Some(e);
        }
    }

    /// Réglages de la voie distante. La clé saisie part au trousseau puis est effacée du champ.
    fn remote_form(&mut self, ui: &mut egui::Ui) -> Option<Request> {
        let p = super::theme::palette(ui.ctx());
        let form = &mut self.reading.remote;
        let mut out = None;
        egui::Frame::group(ui.style()).show(ui, |ui| {
            let before = (form.base_url.clone(), form.model.clone());
            egui::Grid::new("fournisseur")
                .num_columns(2)
                .show(ui, |ui| {
                    ui.label(t!("Adresse", "Address"));
                    ui.add(
                        egui::TextEdit::singleline(&mut form.base_url)
                            .hint_text("https://api.exemple.com/v1")
                            .desired_width(260.0),
                    );
                    ui.end_row();
                    ui.label(t!("Modèle", "Model"));
                    ui.add(egui::TextEdit::singleline(&mut form.model).desired_width(260.0));
                    ui.end_row();
                    ui.label(t!("Clé", "Key"));
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut form.key)
                                .password(true)
                                .hint_text(t!("rangée dans le trousseau", "stored in the keyring"))
                                .desired_width(180.0),
                        );
                        if ui
                            .add_enabled(
                                !form.key.is_empty(),
                                super::theme::secondary(ui, t!("Ranger la clé", "Store key")),
                            )
                            .clicked()
                        {
                            let key = std::mem::take(&mut form.key);
                            out = Some(Request::SaveRemoteKey(crate::inference::Secret::new(
                                key.into_bytes(),
                            )));
                        }
                    });
                    ui.end_row();
                    ui.label(t!("Limite par mois", "Monthly limit"));
                    ui.horizontal(|ui| {
                        field(
                            ui,
                            egui::DragValue::new(&mut form.monthly_tokens)
                                .speed(10_000)
                                .custom_formatter(|n, _| thousands(n as u64))
                                .custom_parser(parse_tokens),
                        );
                        ui.label("tokens");
                        for n in LIMITS {
                            ui.selectable_value(&mut form.monthly_tokens, n, short(n));
                        }
                        super::theme::help(
                            ui,
                            t!(
                                "Repère : la synthèse d’une heure de réunion réserve 30 000 à 40 000 tokens.",
                                "For reference: summarizing a one-hour meeting reserves 30,000 to 40,000 tokens."
                            ),
                        );
                    });
                    ui.end_row();
                });
            // Le consentement vaut pour un fournisseur : il tombe si l'adresse ou le modèle change.
            if (form.base_url.clone(), form.model.clone()) != before {
                form.consent = false;
            }
            super::theme::checkbox(ui, true, &mut form.consent,
                t!("Je suis conscient que mes données seront partagées avec le fournisseur choisi.", "I understand that my data will be shared with the provider I chose."),
            );
            let limit = form.monthly_tokens;
            if limit == 0 {
                ui.colored_label(p.signal, t!("Choisissez une limite. À zéro, rien n’est envoyé.", "Choose a limit. At zero, nothing is sent."));
            } else {
                ui.horizontal(|ui| {
                ui.label(tf!(
                    "Ce mois-ci · {} sur {} tokens", "This month · {} of {} tokens",
                    thousands(form.used),
                    thousands(limit)
                ));
                    super::theme::help(
                        ui,
                        &tf!(
                            "Dont {} réservés et {} incertains. Remis à zéro le 1er du mois (UTC). Estimation : la facture du fournisseur fait foi.",
                            "Including {} reserved and {} uncertain. Resets on the 1st of the month (UTC). Estimate: the provider's invoice prevails.",
                            thousands(form.balance.reserved),
                            thousands(form.balance.uncertain)
                        ),
                    );
                });
                ui.add(
                    egui::ProgressBar::new((form.used as f64 / limit as f64).min(1.) as f32)
                        .desired_height(6.)
                        .desired_width(260.),
                );
            }
            let config = crate::inference::RemoteConfig {
                base_url: form.base_url.clone(),
                model: form.model.clone(),
            };
            let valid = config.endpoint().is_some();
            if !valid && !form.base_url.is_empty() {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    t!("Adresse HTTPS et modèle requis.", "HTTPS address and model required."),
                );
            }
            if ui
                .add_enabled(valid, super::theme::primary(ui, t!("Enregistrer les réglages", "Save settings")))
                .clicked()
            {
                out = Some(Request::SaveRemoteSettings(
                    crate::storage::RemoteSettings {
                        config,
                        monthly_tokens: form.monthly_tokens,
                        consent: form.consent,
                    },
                ));
            }
            if let Some(status) = &form.status {
                ui.small(status);
            }
        });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limite_lisible_et_saisie_avec_espaces() {
        assert_eq!(thousands(1_234_567), "1\u{202f}234\u{202f}567");
        for typed in ["1\u{202f}234\u{202f}567", " 1 234 567 ", "1234567"] {
            assert_eq!(parse_tokens(typed), Some(1_234_567.));
        }
        assert_eq!(parse_tokens("-5"), None);
        assert_eq!(LIMITS.map(short), ["500 k", "1 M", "5 M"]);
    }
}
