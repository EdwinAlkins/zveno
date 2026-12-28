//! Export Markdown d'une révision choisie (P06, D03). L'écriture sans écrasement est dans le
//! bureau. Ce module décide seulement de ce qui est exporté.

use crate::note::{NoteDate, Revision, Visibility};
use crate::proposal::{Kind, Proposal, Review, SourceRef};
use crate::{t, tf};

/// Ce que l'utilisateur a choisi d'exporter. Par défaut, rien de privé.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Choice {
    /// Inclure les blocs privés, sur demande explicite (une note manuelle est privée).
    pub include_private: bool,
    /// L05 · Brouillon de mail de suivi au lieu du compte rendu.
    pub follow_up: bool,
}

/// Document complet : titre, date, projet, révision, puis le corps choisi.
/// Le verbatim brut n'est jamais inclus : seules les sources des propositions sont citées.
pub fn document(
    revision: &Revision,
    date: &NoteDate,
    proposals: &[Proposal],
    choice: Choice,
) -> String {
    let content = revision.content();
    let mut meta = vec![date_label(date)];
    if let Some(project) = &content.project {
        meta.push(tf!("projet {}", "project {}", project.as_str()));
    }
    meta.push(tf!("révision {}", "revision {}", revision.number().get()));
    let body = body(revision, proposals, choice);
    let rest = body
        .split_once("\n\n")
        .map_or("", |(_, rest)| rest)
        .strip_suffix('\n')
        .unwrap_or_default();
    let mut out = format!("# {}\n\n*{}*\n", content.title.trim(), meta.join(" · "));
    if !rest.is_empty() {
        out.push('\n');
        out.push_str(rest);
        out.push('\n');
    }
    out
}

type KindFilter = fn(&Kind) -> bool;

fn action_line(action: &crate::actions::Action) -> String {
    let owner = action.owner.as_ref().map(|f| f.value.clone());
    let due = action.due.as_ref().map(|f| crate::actions::iso(f.value));
    let extra: Vec<String> = [owner, due].into_iter().flatten().collect();
    if extra.is_empty() {
        format!("- {}", action.text)
    } else {
        format!("- {} ({})", action.text, extra.join(", "))
    }
}

/// L05 · Brouillon de mail de suivi : seulement les propositions **acceptées** et les actions du
/// compte rendu **confirmées** (E03), rangées par type. Ni le reste de la note, privé par défaut,
/// ni une action encore marquée « ? », ni référence technique. Rien n'est envoyé.
pub fn follow_up(revision: &Revision, date: &NoteDate, proposals: &[Proposal]) -> String {
    let title = revision.content().title.trim();
    let day = date_label(date);
    let day = day.split(' ').next().unwrap_or_default();
    let accepted: Vec<&Proposal> = proposals
        .iter()
        .filter(|p| p.review() == Review::Accepted)
        .collect();
    let report = crate::report::only_report(&revision.content().text());
    let confirmed: Vec<_> = crate::actions::parse(&report, 0)
        .into_iter()
        .filter(|a| !a.pending())
        .collect();
    let mut out = tf!(
        "Objet : Suivi · {title} ({day})\n\nBonjour,\n\n",
        "Subject: Follow-up · {title} ({day})\n\nHello,\n\n"
    );
    if accepted.is_empty() && confirmed.is_empty() {
        out.push_str(t!(
            "Merci pour la réunion. Aucune décision ni action n'a été retenue.\n",
            "Thank you for the meeting. No decisions or actions were recorded.\n"
        ));
    } else {
        out.push_str(t!(
            "Merci pour la réunion. Voici ce que nous avons retenu.\n",
            "Thank you for the meeting. Here is what we agreed on.\n"
        ));
        let sections: [(&str, KindFilter); 3] = [
            (t!("Décisions", "Decisions"), |k| {
                matches!(k, Kind::Decision)
            }),
            ("Actions", |k| matches!(k, Kind::Action { .. })),
            (t!("Questions ouvertes", "Open questions"), |k| {
                matches!(k, Kind::OpenQuestion)
            }),
        ];
        for (heading, keep) in sections {
            let mut items: Vec<String> = accepted
                .iter()
                .filter(|p| keep(p.kind()))
                .map(|p| match p.kind() {
                    Kind::Action { owner, due } => {
                        let extra: Vec<String> =
                            [owner.clone(), due.clone()].into_iter().flatten().collect();
                        if extra.is_empty() {
                            format!("- {}", p.text())
                        } else {
                            format!("- {} ({})", p.text(), extra.join(", "))
                        }
                    }
                    _ => format!("- {}", p.text()),
                })
                .collect();
            if heading == "Actions" {
                for action in &confirmed {
                    let line = action_line(action);
                    // La même action a pu être acceptée aussi dans la relecture.
                    if !accepted.iter().any(|p| p.text() == action.text) && !items.contains(&line) {
                        items.push(line);
                    }
                }
            }
            if !items.is_empty() {
                out.push_str(&format!("\n{heading}\n{}\n", items.join("\n")));
            }
        }
    }
    out.push_str(t!("\nBonne journée,\n", "\nBest regards,\n"));
    out
}

/// Date locale de la note, au format `AAAA-MM-JJ HH:MM (zone)`.
pub fn date_label(date: &NoteDate) -> String {
    let local = date.utc_ms().div_euclid(60_000) + i64::from(date.offset_minutes());
    let (days, minutes) = (local.div_euclid(1440), local.rem_euclid(1440));
    let (y, m, d) = civil(days);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02} ({})",
        minutes / 60,
        minutes % 60,
        date.zone()
    )
}

/// Jour civil depuis le 1970-01-01 (algorithme de H. Hinnant).
pub fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// Titre, blocs partageables, puis propositions **acceptées** avec leurs sources.
/// Les blocs privés et les propositions non acceptées sont exclus.
pub fn markdown(revision: &Revision, proposals: &[Proposal]) -> String {
    body(revision, proposals, Choice::default())
}

fn body(revision: &Revision, proposals: &[Proposal], choice: Choice) -> String {
    let content = revision.content();
    let mut out = format!("# {}\n\n", content.title.trim());
    for block in &content.blocks {
        if block.visibility == Visibility::Shareable || choice.include_private {
            out.push_str(&block.text);
            out.push_str("\n\n");
        }
    }
    let accepted: Vec<&Proposal> = proposals
        .iter()
        .filter(|p| p.review() == Review::Accepted)
        .collect();
    if !accepted.is_empty() {
        out.push_str(t!("## Propositions relues\n\n", "## Reviewed items\n\n"));
        for proposal in accepted {
            let kind = match proposal.kind() {
                Kind::Decision => t!("Décision", "Decision").to_owned(),
                Kind::OpenQuestion => t!("Question ouverte", "Open question").to_owned(),
                Kind::Action { owner, due } => {
                    let mut label = "Action".to_owned();
                    if let Some(owner) = owner {
                        label.push_str(&format!(" · {owner}"));
                    }
                    if let Some(due) = due {
                        label.push_str(&format!(" · {due}"));
                    }
                    label
                }
            };
            let sources: Vec<String> = proposal
                .evidence()
                .iter()
                .map(|e| match &e.source {
                    SourceRef::Segment { segment, revision } => {
                        format!("{} v{}", segment.as_str(), revision.get())
                    }
                    SourceRef::Block {
                        note,
                        block,
                        revision,
                    } => format!("{}/{} v{}", note.as_str(), block.as_str(), revision.get()),
                })
                .collect();
            out.push_str(&format!(
                "- **{kind}** — {} ({})\n",
                proposal.text(),
                sources.join(", ")
            ));
        }
        out.push('\n');
    }
    out.pop();
    out
}
