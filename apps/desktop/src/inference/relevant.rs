//! L02 · Passages utiles à une question : ceux qui en reprennent les mots, avec leurs
//! voisins, plus les toutes dernières phrases. Le moteur local lit ainsi quelques dizaines
//! de passages au lieu de toute la séance, ce qui raccourcit nettement l'attente.

use carnet_application::notes::terms;

/// Passages envoyés au plus pour une question.
pub const QUESTION_PASSAGES: usize = 60;
/// Dernières phrases toujours jointes (« qu'est-ce qu'il vient de dire ? »).
const RECENT: usize = 8;

/// Sous-ensemble chronologique des passages pour une question.
pub fn relevant_passages(question: &str, passages: Vec<(u64, String)>) -> Vec<(u64, String)> {
    if passages.len() <= QUESTION_PASSAGES {
        return passages;
    }
    let wanted = terms(question);
    let mut scored: Vec<(usize, usize)> = passages
        .iter()
        .enumerate()
        .map(|(i, (_, text))| {
            let have = terms(text);
            (wanted.iter().filter(|w| have.contains(w)).count(), i)
        })
        .filter(|(score, _)| *score > 0)
        .collect();
    let n = passages.len();
    let mut keep = vec![false; n];
    keep[n - RECENT..].fill(true);
    // Meilleurs scores d'abord, les plus récents en cas d'égalité.
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    let mut count = RECENT;
    for (_, i) in scored {
        for slot in &mut keep[i.saturating_sub(1)..=(i + 1).min(n - 1)] {
            if count < QUESTION_PASSAGES && !*slot {
                *slot = true;
                count += 1;
            }
        }
        if count >= QUESTION_PASSAGES {
            break;
        }
    }
    // Rien de reconnu : les derniers passages, comme un rattrapage.
    if count == RECENT {
        let from = (n - RECENT).saturating_sub(QUESTION_PASSAGES - RECENT);
        keep[from..n - RECENT].fill(true);
    }
    passages
        .into_iter()
        .zip(keep)
        .filter_map(|(p, k)| k.then_some(p))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meeting() -> Vec<(u64, String)> {
        (0..200)
            .map(|i| {
                let text = match i {
                    40 => "On installe les stands la semaine prochaine.".to_owned(),
                    120 => "Marc reprend l'installation des stands.".to_owned(),
                    _ => format!("Phrase banale numéro {i}."),
                };
                (i as u64 * 1000, text)
            })
            .collect()
    }

    #[test]
    fn mots_de_la_question_voisins_et_fin_de_seance() {
        let kept = relevant_passages("Où en est l'installation des stands ?", meeting());
        let at: Vec<u64> = kept.iter().map(|(ms, _)| ms / 1000).collect();
        for i in [39, 40, 41, 119, 120, 121, 192, 199] {
            assert!(at.contains(&i), "{i} absent : {at:?}");
        }
        assert!(kept.len() <= QUESTION_PASSAGES);
        // Ordre chronologique conservé.
        assert!(at.windows(2).all(|w| w[0] < w[1]));
        // Les accents et les petits mots ne comptent pas.
        assert_eq!(terms("Où en est l'équipe ?"), ["equipe"]);
    }

    #[test]
    fn question_vague_garde_les_derniers_passages() {
        let kept = relevant_passages("Résume", meeting());
        assert_eq!(kept.len(), QUESTION_PASSAGES);
        assert_eq!(kept.first().unwrap().0, 140_000);
        let short: Vec<(u64, String)> = meeting().into_iter().take(30).collect();
        assert_eq!(relevant_passages("migration", short.clone()), short);
    }
}
