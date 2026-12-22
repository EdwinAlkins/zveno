//! Recherche dans les versions enregistrées. Une seule lecture en vol, même pendant la frappe.

use carnet_core::NoteId;
use carnet_core::{t, tf};
use eframe::egui;

use super::clock::local_day;
use crate::storage::{Filter, Hit, Request, Saver, SendError};

const LIMIT: usize = 50;
const DAY: i64 = 86_400_000;

#[derive(Default)]
struct Criteria {
    input: String,
    project: String,
    from: String,
    to: String,
}

impl Criteria {
    fn filter(&self) -> Result<Filter, String> {
        let project = self.project.trim();
        let from = midnight(&self.from)?;
        let to = midnight(&self.to)?.map(|t| t + DAY - 1);
        if matches!((from, to), (Some(a), Some(b)) if a > b) {
            return Err(t!(
                "La date de début dépasse la date de fin.",
                "The start date is after the end date."
            )
            .into());
        }
        Ok(Filter {
            project: (!project.is_empty()).then(|| project.to_owned()),
            from_utc_ms: from,
            to_utc_ms: to,
        })
    }
}

/// Inverse de `civil` du cœur. L'aller-retour rejette les jours inexistants.
fn midnight(input: &str) -> Result<Option<i64>, String> {
    let input = input.trim();
    if input.is_empty() {
        return Ok(None);
    }
    let invalid = t!(
        "Date attendue au format AAAA-MM-JJ.",
        "Expected date format: YYYY-MM-DD."
    );
    let mut parts = input.split('-');
    let mut next = || {
        parts
            .next()
            .and_then(|s| s.parse::<i64>().ok())
            .ok_or(invalid)
    };
    let (year, month, day) = (next()?, next()?, next()?);
    if !(1..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return Err(invalid.into());
    }
    // Année commençant en mars pour placer le jour bissextile en fin d'année.
    let y = year - i64::from(month <= 2);
    let m = (month + 9) % 12;
    let days = 365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + day - 1 - 719_468;
    let utc_ms = days * DAY;
    if local_day(utc_ms, 0) != input {
        return Err(invalid.into());
    }
    Ok(Some(utc_ms))
}

#[derive(Default)]
pub(super) struct Search {
    criteria: Criteria,
    pub focus: bool,
    pub jump: Option<(String, String)>,
    show_filters: bool,
    reset_scroll: bool,
    generation: u64,
    pending: Option<u64>,
    response: Option<Result<Vec<Hit>, String>>,
}

impl Search {
    /// Recherche indépendante dont les numéros de génération commencent à `base`, pour que
    /// les accusés de deux recherches (barre latérale, barre centrale) ne se mélangent pas.
    pub fn starting_at(base: u64) -> Self {
        Self {
            generation: base,
            ..Default::default()
        }
    }

    /// Remplace la saisie et relance la recherche à la prochaine occasion.
    pub fn set_input(&mut self, input: &str) {
        if self.criteria.input != input {
            self.criteria.input = input.to_owned();
            self.invalidate();
        }
    }

    /// Dernière réponse reçue pour la saisie courante.
    pub fn hits(&self) -> Option<&Result<Vec<Hit>, String>> {
        self.response.as_ref()
    }

    /// Saisie courante, pour une question sur toutes les réunions (L06).
    pub fn input(&self) -> &str {
        &self.criteria.input
    }

    pub fn active(&self) -> bool {
        let c = &self.criteria;
        [&c.input, &c.project, &c.from, &c.to]
            .iter()
            .any(|s| !s.trim().is_empty())
    }

    pub fn invalidate(&mut self) {
        self.generation += 1;
        self.response = None;
    }

    pub fn dispatch(&mut self, saver: &Saver) {
        if self.pending.is_some() || self.response.is_some() || !self.active() {
            return;
        }
        let filter = match self.criteria.filter() {
            Ok(filter) => filter,
            Err(message) => {
                self.response = Some(Err(message));
                return;
            }
        };
        let request = Request::Search {
            generation: self.generation,
            input: self.criteria.input.clone(),
            filter,
            limit: LIMIT,
        };
        match saver.send(request) {
            Ok(()) => self.pending = Some(self.generation),
            Err(SendError::Full(_)) => {} // Réessayer au prochain accusé.
            Err(SendError::Stopped(_)) => {
                self.response = Some(Err(t!("Recherche arrêtée", "Search stopped").into()))
            }
        }
    }

    pub fn receive(&mut self, generation: u64, result: Result<Vec<Hit>, String>) {
        if self.pending == Some(generation) {
            self.pending = None;
            if self.generation == generation {
                self.response = Some(result);
            }
        }
    }

    pub fn fields(&mut self, ui: &mut egui::Ui) -> bool {
        let p = super::theme::palette(ui.ctx());
        let field = egui::Frame::new()
            .fill(p.paper)
            .corner_radius(17.)
            .stroke(egui::Stroke::new(1., p.rule))
            .inner_margin(egui::Margin::symmetric(10, 4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    super::icons::inline(ui, super::icons::Icon::Search, 15., p.muted);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.criteria.input)
                            .id(egui::Id::unique("recherche-texte"))
                            .hint_text(t!("Rechercher · Ctrl+F", "Search · Ctrl+F"))
                            .font(egui::TextStyle::Button)
                            .align(egui::Align2::LEFT_CENTER)
                            .frame(egui::Frame::NONE)
                            .desired_width(f32::INFINITY),
                    )
                })
                .inner
            })
            .inner;
        if std::mem::take(&mut self.focus) {
            field.request_focus();
        }
        let mut changed = field.changed();
        ui.horizontal(|ui| {
            let c = &self.criteria;
            let label = if [&c.project, &c.from, &c.to]
                .iter()
                .any(|s| !s.trim().is_empty())
            {
                t!("Filtres actifs", "Filters on")
            } else {
                t!("Filtres", "Filters")
            };
            ui.toggle_value(
                &mut self.show_filters,
                egui::RichText::new(label).small().color(p.muted),
            );
            if self.active() && ui.button(t!("Effacer", "Clear")).clicked() {
                self.criteria = Criteria::default();
                changed = true;
            }
        });
        if self.show_filters {
            let c = &mut self.criteria;
            changed |= ui
                .add(
                    egui::TextEdit::singleline(&mut c.project)
                        .hint_text(t!("Projet exact", "Exact project")),
                )
                .changed();
            ui.small(t!("Dates incluses · UTC", "Dates included · UTC"));
            for (label, text) in [(t!("Du", "From"), &mut c.from), (t!("Au", "To"), &mut c.to)] {
                ui.horizontal(|ui| {
                    ui.label(label);
                    changed |= ui
                        .add(
                            egui::TextEdit::singleline(text)
                                .hint_text(t!("AAAA-MM-JJ", "YYYY-MM-DD")),
                        )
                        .changed();
                });
            }
        }
        if changed {
            self.invalidate();
            self.reset_scroll = true;
        }
        changed
    }

    pub fn results(&mut self, ui: &mut egui::Ui, open: Option<&NoteId>) -> Option<NoteId> {
        let hits = match &self.response {
            None => {
                ui.label(t!("Recherche…", "Searching…"));
                return None;
            }
            Some(Err(message)) => {
                ui.colored_label(ui.visuals().error_fg_color, message);
                return None;
            }
            Some(Ok(hits)) if hits.is_empty() => {
                ui.label(t!("Aucun résultat", "No results"));
                return None;
            }
            Some(Ok(hits)) => hits,
        };
        ui.small(match hits.len() {
            1 => t!("1 résultat", "1 result").to_owned(),
            LIMIT => tf!("{LIMIT} premiers résultats", "First {LIMIT} results"),
            n => tf!("{n} résultats", "{n} results"),
        });
        let mut chosen = None;
        let mut area = egui::ScrollArea::vertical().id_salt("recherche");
        if std::mem::take(&mut self.reset_scroll) {
            area = area.vertical_scroll_offset(0.0);
        }
        area.show(ui, |ui| {
            for hit in hits {
                ui.separator();
                let day = local_day(hit.utc_ms, 0);
                ui.small(tf!(
                    "{day} UTC · révision {}",
                    "{day} UTC · revision {}",
                    hit.revision
                ));
                if let Some(text) = &hit.segment_text {
                    let who = match hit.track.as_deref() {
                        Some("micro") => t!("Moi · ", "Me · "),
                        Some(_) => "Participants · ",
                        None => "",
                    };
                    egui::CollapsingHeader::new(tf!(
                        "Verbatim · {who}{} · {}",
                        "Transcript · {who}{} · {}",
                        hit.session,
                        hit.reference
                    ))
                    .id_salt((&hit.session, &hit.reference))
                    .show(ui, |ui| {
                        ui.label(text);
                        if ui.button(t!("Voir le passage", "View passage")).clicked() {
                            self.jump = Some((hit.session.clone(), hit.reference.clone()));
                        }
                    });
                    ui.label(&hit.snippet);
                } else {
                    let current = open.is_some_and(|id| id.as_str() == hit.reference);
                    let mut label = hit.title.clone();
                    if !hit.project.is_empty() {
                        label.push_str(&format!(" · {}", hit.project));
                    }
                    label.push_str(&format!("\n{}", hit.snippet));
                    if ui
                        .add(egui::Button::selectable(current, label).wrap())
                        .clicked()
                    {
                        chosen = NoteId::new(&hit.reference).ok();
                    }
                }
            }
        });
        chosen
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jours_utc_inclus_et_dates_invalides() {
        let mut c = Criteria {
            from: "1970-01-01".into(),
            to: "1970-01-01".into(),
            ..Default::default()
        };
        assert_eq!(c.filter().unwrap().from_utc_ms, Some(0));
        assert_eq!(c.filter().unwrap().to_utc_ms, Some(DAY - 1));
        c.from = "1970-01-02".into();
        assert!(c.filter().is_err());
        assert!(midnight("2000-02-29").is_ok());
        assert!(midnight("2100-02-29").is_err());
        assert!(midnight("2026-04-31").is_err());
        assert!(midnight("999999999999999999-01-01").is_err());
        assert_eq!(midnight("  ").unwrap(), None);
    }

    #[test]
    fn une_reponse_retardee_ne_remplace_jamais_la_derniere_recherche() {
        let mut search = Search {
            pending: Some(0),
            ..Default::default()
        };
        search.invalidate();
        search.receive(0, Ok(vec![]));
        assert!(search.pending.is_none());
        assert!(search.response.is_none());
        search.pending = Some(1);
        search.receive(1, Ok(vec![]));
        search.receive(0, Err("périmé".into()));
        assert!(matches!(search.response, Some(Ok(_))));
    }
}
