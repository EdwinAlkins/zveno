//! Sans casque, le micro reprend la voix des participants sortie des haut-parleurs. La même
//! phrase est alors transcrite deux fois, dont une attribuée à tort à la personne.
//!
//! Un passage du micro est un écho si la piste système dit la même chose au même moment. Dans
//! le doute il est gardé : mieux vaut un doublon visible qu'une parole de la personne cachée.
use crate::Track;

/// Écart toléré entre les deux pistes, dont les phrases ne sont pas coupées aux mêmes endroits.
const MARGIN_MS: u64 = 1_000;
/// Un passage court se retrouve facilement par hasard : il doit être dit en même temps.
const SHORT_MARGIN_MS: u64 = 300;
/// Le découpeur borne un passage à 20 s, plus le regroupement en cas de retard.
const LONGEST_MS: u64 = 30_000;
/// En dessous, le passage est court.
const LONG: usize = 5;
/// Autant de mots de suite absents de l'autre piste sont ceux de la personne.
const OWN_WORDS: usize = 5;
/// Échos longs nécessaires avant de juger une séance. Au casque, il n'y en a pas.
const PROOFS: usize = 3;

#[derive(Clone, Copy, Debug)]
pub struct Said<'a> {
    pub track: Track,
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: &'a str,
}

fn words(text: &str) -> Vec<String> {
    let plain = |c: char| match c {
        'à' | 'â' | 'ä' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'î' | 'ï' => 'i',
        'ô' | 'ö' => 'o',
        'ù' | 'û' | 'ü' => 'u',
        'ç' => 'c',
        c => c,
    };
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.to_lowercase().chars().map(plain).collect())
        .collect()
}

/// Mots de `mine` retrouvés dans le même ordre dans `other`, et plus longue suite absente.
fn shared(mine: &[String], other: &[&String]) -> (usize, usize) {
    let width = other.len() + 1;
    let mut best = vec![0u16; (mine.len() + 1) * width];
    for i in (0..mine.len()).rev() {
        for j in (0..other.len()).rev() {
            best[i * width + j] = if mine[i] == *other[j] {
                best[(i + 1) * width + j + 1] + 1
            } else {
                best[(i + 1) * width + j].max(best[i * width + j + 1])
            };
        }
    }
    let (mut i, mut j, mut found, mut own, mut longest) = (0, 0, 0, 0, 0);
    while i < mine.len() {
        if j < other.len() && mine[i] == *other[j] {
            (i, j, found, own) = (i + 1, j + 1, found + 1, 0);
        } else if j < other.len() && best[(i + 1) * width + j] < best[i * width + j + 1] {
            j += 1;
        } else {
            i += 1;
            own += 1;
            longest = longest.max(own);
        }
    }
    (found, longest)
}

/// Pour chaque passage, vrai s'il est un écho. L'ordre d'entrée est libre.
pub fn echoes(said: &[Said<'_>]) -> Vec<bool> {
    let mut output: Vec<(&Said, Vec<String>)> = said
        .iter()
        .filter(|s| s.track == Track::Output)
        .map(|s| (s, words(s.text)))
        .collect();
    output.sort_by_key(|(s, _)| s.start_ms);
    let mut result = vec![false; said.len()];
    let mut brief = Vec::new();
    let mut proofs = 0;
    for (n, s) in said.iter().enumerate() {
        if s.track != Track::Microphone {
            continue;
        }
        let mine = words(s.text);
        let long = mine.len() >= LONG;
        let margin = if long { MARGIN_MS } else { SHORT_MARGIN_MS };
        let (from, to) = (s.start_ms.saturating_sub(margin), s.end_ms + margin);
        let first = output.partition_point(|(o, _)| o.start_ms + LONGEST_MS < from);
        let other: Vec<&String> = output[first..]
            .iter()
            .take_while(|(o, _)| o.start_ms < to)
            .filter(|(o, _)| o.end_ms > from)
            .flat_map(|(_, words)| words)
            .collect();
        if mine.len() < 2 || other.is_empty() {
            // Un mot seul, « oui » surtout, peut être la réponse de la personne.
            continue;
        }
        let (found, own) = shared(&mine, &other);
        if long && found * 10 >= mine.len() * 7 && own < OWN_WORDS {
            result[n] = true;
            proofs += 1;
        } else if !long && found == mine.len() {
            brief.push(n);
        }
    }
    if proofs < PROOFS {
        return vec![false; said.len()];
    }
    for n in brief {
        result[n] = true;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(track: Track, start_ms: u64, end_ms: u64, text: &str) -> Said<'_> {
        Said {
            track,
            start_ms,
            end_ms,
            text,
        }
    }
    const ME: Track = Track::Microphone;
    const THEM: Track = Track::Output;

    /// Réunion fictive sur haut-parleurs : trois échos nets, à compléter.
    fn speakers() -> Vec<Said<'static>> {
        vec![
            said(
                THEM,
                0,
                4_000,
                "Bonjour, on commence par le plan des stands.",
            ),
            said(ME, 100, 4_100, "bonjour on commence par le plan des stands"),
            said(
                THEM,
                10_000,
                18_000,
                "Le traiteur a répondu hier. Il reste à choisir le menu pour samedi.",
            ),
            said(ME, 10_100, 12_000, "Le traiteur a répondu hier"),
            said(ME, 12_500, 18_200, "il reste à choisir un menu pour samedi"),
        ]
    }

    #[test]
    fn voix_des_participants_reprise_par_le_micro() {
        assert_eq!(echoes(&speakers()), [false, true, false, true, true]);
    }

    #[test]
    fn parole_de_la_personne_gardee() {
        let mut all = speakers();
        let own = [
            // Réponse d'un mot, même dite aussi en face.
            said(THEM, 30_000, 31_000, "Oui."),
            said(ME, 30_100, 30_900, "Oui."),
            // Phrase propre pendant que l'autre parle.
            said(
                THEM,
                40_000,
                45_000,
                "On garde la grande salle pour la réunion.",
            ),
            said(
                ME,
                41_000,
                44_000,
                "je préfère la petite, elle est moins chère",
            ),
            // Écho suivi d'une vraie réponse dans le même passage.
            said(
                THEM,
                50_000,
                53_000,
                "Est-ce que tu peux appeler la mairie demain matin ?",
            ),
            said(
                ME,
                50_100,
                56_000,
                "est-ce que tu peux appeler la mairie demain matin oui je les appelle vers neuf heures",
            ),
            // Même phrase, répétée bien plus tard.
            said(
                ME,
                90_000,
                94_000,
                "bonjour on commence par le plan des stands",
            ),
        ];
        let from = all.len();
        all.extend(own);
        assert_eq!(echoes(&all)[from..], [false; 7]);
    }

    #[test]
    fn passage_court_masque_seulement_si_la_seance_a_de_l_echo() {
        let brief = [
            said(THEM, 60_000, 61_000, "Très bien, parfait."),
            said(ME, 60_100, 61_100, "très bien parfait"),
        ];
        assert_eq!(echoes(&brief), [false, false]);
        let mut all = speakers();
        all.extend(brief);
        assert_eq!(echoes(&all)[5..], [false, true]);
    }

    #[test]
    fn ordre_d_arrivee_indifferent() {
        let mut all = speakers();
        all.reverse();
        assert_eq!(echoes(&all), [true, true, false, true, false]);
        assert!(echoes(&[]).is_empty());
    }
}
