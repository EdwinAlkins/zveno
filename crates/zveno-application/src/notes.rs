//! Notes personnelles rapprochées de la transcription. Elles disent ce qui compte pour la
//! personne, jamais ce qui a été dit : seul un passage de la réunion sert de preuve.
use std::collections::BTreeMap;
use zveno_i18n::lang::{Lang, with};
use zveno_i18n::tr;

/// Une ligne plus longue est coupée : c'est un repère, pas une source.
const LINE_CHARS: usize = 200;
const LINES: usize = 200;

const STOP: &[&str] = &[
    "les", "des", "une", "est", "que", "qui", "quoi", "pour", "dans", "par", "sur", "avec", "pas",
    "plus", "mais", "son", "ses", "leur", "leurs", "nous", "vous", "ils", "elle", "elles", "ont",
    "été", "etre", "avoir", "fait", "faire", "dit", "cette", "ces", "cet", "aux", "comment",
    "quand", "quel", "quelle", "quels", "quelles", "pourquoi", "est-ce", "the", "and", "what",
    "who", "how", "was", "were", "did", "does", "about", "reunion", "for", "with", "not", "this",
    "that", "are", "our", "from", "have", "has", "meeting",
];

fn fold(c: char) -> char {
    match c {
        'à' | 'â' | 'ä' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'î' | 'ï' => 'i',
        'ô' | 'ö' => 'o',
        'ù' | 'û' | 'ü' => 'u',
        'ç' => 'c',
        c => c,
    }
}

/// Racines des mots significatifs : minuscules, sans accent, six lettres au plus.
pub fn terms(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in text
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '-')
        .map(|w| w.trim_matches('-'))
    {
        // Les nombres comptent même courts : dates, montants, numéros de ticket.
        let number = !word.is_empty() && word.chars().all(|c| c.is_ascii_digit());
        if (word.chars().count() < 3 && !number) || STOP.contains(&word) {
            continue;
        }
        let root: String = word.chars().map(fold).take(6).collect();
        if !STOP.contains(&root.as_str()) && !out.contains(&root) {
            out.push(root);
        }
    }
    out
}

fn number(term: &str) -> bool {
    term.chars().all(|c| c.is_ascii_digit() || c == '-')
}

/// Ligne des participants reprise de l'agenda, dans toute langue de l'application.
fn is_attendees(line: &str) -> bool {
    Lang::ALL.into_iter().any(|l| {
        let rest = with(l, || line.strip_prefix(tr!("participants")));
        rest.is_some_and(|r| r.starts_with(" · "))
    })
}

/// Lignes utiles d'une note : sans compte rendu déjà écrit, titres, date ni participants.
pub fn lines<'a>(blocks: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for block in blocks {
        let text = zveno_core::report::without_report(block);
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('#') || is_attendees(line) {
                continue;
            }
            let line = line.trim_start_matches(|c: char| "-*•>[]".contains(c) || c.is_whitespace());
            let line: String = line
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(LINE_CHARS)
                .collect();
            if out.len() < LINES && terms(&line).iter().any(|t| !number(t)) && !out.contains(&line)
            {
                out.push(line);
            }
        }
    }
    out
}

/// Pour chaque note, les passages qui en reprennent les mots, les plus proches d'abord.
/// Un mot présent partout ne rapproche rien.
pub fn related(notes: &[String], passages: &[&str]) -> Vec<Vec<usize>> {
    if notes.is_empty() {
        return Vec::new();
    }
    let passages: Vec<Vec<String>> = passages.iter().map(|p| terms(p)).collect();
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    for term in passages.iter().flatten() {
        *seen.entry(term).or_default() += 1;
    }
    let common = (passages.len() / 5).max(5);
    notes
        .iter()
        .map(|note| {
            let mut wanted = terms(note);
            wanted.retain(|t| seen.get(t.as_str()).is_none_or(|n| *n <= common));
            let mut found: Vec<(usize, usize)> = passages
                .iter()
                .enumerate()
                .filter_map(|(i, have)| {
                    let shared: Vec<_> = wanted.iter().filter(|t| have.contains(t)).collect();
                    let n = shared.len();
                    ((n >= 2 || n * 2 >= wanted.len()) && shared.iter().any(|t| !number(t)))
                        .then_some((n, i))
                })
                .collect();
            found.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
            found.into_iter().map(|(_, i)| i).collect()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lignes_utiles_sans_compte_rendu_ni_participants() {
        let note = format!(
            "2026-12-22 · 10:00 – 11:00\nParticipants · Alice Martin\n\n## Budget\n- [ ] Relancer  Thomas\n- \n## Compte rendu\n\nBudget validé.\n\n{}\nAprès coup",
            zveno_core::report::footer()
        );
        assert_eq!(
            lines([note.as_str()].into_iter()),
            ["Relancer Thomas", "Après coup"]
        );
    }

    #[test]
    fn rapprochement_par_les_mots_rares() {
        let notes = [
            "Relancer Thomas",
            "Budget à vérifier",
            "Vacances",
            "Atlas 2027",
        ]
        .map(String::from);
        let mut passages = vec!["On parle du projet Atlas"; 10];
        passages.extend([
            "Thomas n'a pas répondu.",
            "Je relance Thomas demain.",
            "Le budget dépasse de 2027 euros.",
        ]);
        let found = related(&notes, &passages);
        assert_eq!(found, [vec![11, 10], vec![12], vec![], vec![]]);
    }
}
