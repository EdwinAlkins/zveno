//! E03 · Actions d'une note : une ligne de liste à cocher, lisible telle quelle.
//!
//! ```text
//! - [ ] Compléter le sprint · Kevin ? · 2026-12-19 ?     à confirmer
//! - [ ] Compléter le sprint · **Kevin** · 2026-12-19     confirmée
//! ```
//! Le texte de la note fait foi. Un « ? » marque une proposition : Zveno n'attribue rien seul.
use crate::export::civil;
use std::collections::BTreeSet;
use std::ops::Range;
use zveno_i18n::lang::{Lang, with};
use zveno_i18n::tr;

const SEPARATOR: &str = " · ";
/// Écrit dans la note quand personne n'est nommé.
fn nobody() -> &'static str {
    tr!("action-owner-missing")
}

/// Échéance dite pendant la réunion, avant d'être ramenée à un jour précis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum When {
    /// Nombre de jours après la réunion.
    After(i64),
    /// Lundi vaut 0. Toujours après le jour de la réunion.
    Weekday(i64),
    Date {
        year: Option<i64>,
        month: u32,
        day: u32,
    },
}

impl When {
    /// Jour civil depuis le 1970-01-01. `None` pour une date impossible.
    pub fn day(self, reference: i64) -> Option<i64> {
        match self {
            Self::After(days) => Some(reference + days),
            Self::Weekday(wanted) => {
                let today = weekday(reference);
                Some(reference + (wanted - today - 1).rem_euclid(7) + 1)
            }
            Self::Date { year, month, day } => match year {
                Some(year) => day_number(year, month, day),
                // Sans année : la prochaine à partir de la réunion.
                None => {
                    let (year, ..) = civil(reference);
                    (year..=year + 1)
                        .filter_map(|y| day_number(y, month, day))
                        .find(|d| *d >= reference)
                }
            },
        }
    }
}

/// Lundi vaut 0.
pub fn weekday(day: i64) -> i64 {
    (day + 3).rem_euclid(7)
}

/// Inverse de [`civil`]. Refuse une date qui n'existe pas.
pub fn day_number(year: i64, month: u32, day: u32) -> Option<i64> {
    if !(1..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let shifted = i64::from((month + 9) % 12);
    let doy = (153 * shifted + 2) / 5 + i64::from(day) - 1;
    let number = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    (civil(number) == (year, month, day)).then_some(number)
}

/// `AAAA-MM-JJ`, la même écriture dans les deux langues.
pub fn iso(day: i64) -> String {
    let (y, m, d) = civil(day);
    format!("{y:04}-{m:02}-{d:02}")
}

pub fn from_iso(text: &str) -> Option<i64> {
    match numbers(text, '-')?[..] {
        [y, m, d] if text.len() == 10 => day_number(y.into(), m, d),
        _ => None,
    }
}

fn numbers(text: &str, separator: char) -> Option<Vec<u32>> {
    text.split(separator)
        .map(|n| {
            n.chars()
                .all(|c| c.is_ascii_digit())
                .then(|| n.parse().ok())?
        })
        .collect()
}

/// Mots d'une phrase. Les tirets et barres restent dans le mot : « après-demain », « 19/12 ».
fn words(text: &str) -> Vec<&str> {
    text.split(|c: char| !c.is_alphanumeric() && !matches!(c, '-' | '/'))
        .filter(|w| !w.is_empty())
        .collect()
}

fn month(word: &str) -> Option<u32> {
    const MONTHS: [(&str, &str); 12] = [
        ("janvier", "january"),
        ("février", "february"),
        ("mars", "march"),
        ("avril", "april"),
        ("mai", "may"),
        ("juin", "june"),
        ("juillet", "july"),
        ("août", "august"),
        ("septembre", "september"),
        ("octobre", "october"),
        ("novembre", "november"),
        ("décembre", "december"),
    ];
    let at = MONTHS
        .iter()
        .position(|(fr, en)| word == *fr || word == *en)?;
    Some(at as u32 + 1)
}

fn numeric(word: &str) -> Option<When> {
    if let Some(day) = from_iso(word) {
        let (year, month, day) = civil(day);
        return Some(When::Date {
            year: Some(year),
            month,
            day,
        });
    }
    let (year, month, day) = match numbers(word, '/').or_else(|| numbers(word, '-'))?[..] {
        [d, m, y] => (Some(if y < 100 { 2000 + y } else { y }.into()), m, d),
        // « 24/7 » mis à part, deux nombres séparés par une barre sont un jour et un mois.
        [d, m] if word.contains('/') && word != "24/7" => (None, m, d),
        _ => return None,
    };
    let date = When::Date { year, month, day };
    date.day(0).map(|_| date)
}

/// Échéances dites en français ou en anglais.
pub fn dates(text: &str) -> BTreeSet<When> {
    const DAYS: [(&str, &str); 7] = [
        ("lundi", "monday"),
        ("mardi", "tuesday"),
        ("mercredi", "wednesday"),
        ("jeudi", "thursday"),
        ("vendredi", "friday"),
        ("samedi", "saturday"),
        ("dimanche", "sunday"),
    ];
    let lower = text.to_lowercase();
    let words = words(&lower);
    let mut found = BTreeSet::new();
    let mut at = 0;
    while at < words.len() {
        let rest = &words[at..];
        let day_of = |w: &str| {
            let w = ["er", "st", "nd", "rd", "th"]
                .iter()
                .find_map(|s| w.strip_suffix(s))
                .unwrap_or(w);
            w.parse::<u32>().ok().filter(|d| (1..=31).contains(d))
        };
        let year = |w: Option<&&str>| {
            w.and_then(|y| y.parse::<i64>().ok())
                .filter(|y| (2000..2100).contains(y))
        };
        let (when, used) = match rest {
            ["aujourd", "hui", ..] => (Some(When::After(0)), 2),
            ["today" | "tonight", ..] => (Some(When::After(0)), 1),
            ["day", "after", "tomorrow", ..] => (Some(When::After(2)), 3),
            ["après-demain", ..] => (Some(When::After(2)), 1),
            ["après", "demain", ..] => (Some(When::After(2)), 2),
            ["demain" | "tomorrow", ..] => (Some(When::After(1)), 1),
            [first, second, ..] if day_of(first).is_some() && month(second).is_some() => {
                let year = year(rest.get(2));
                let when = When::Date {
                    year,
                    month: month(second).unwrap_or(1),
                    day: day_of(first).unwrap_or(1),
                };
                (Some(when), 2 + usize::from(year.is_some()))
            }
            [first, second, ..] if month(first).is_some() && day_of(second).is_some() => {
                let year = year(rest.get(2));
                let when = When::Date {
                    year,
                    month: month(first).unwrap_or(1),
                    day: day_of(second).unwrap_or(1),
                };
                (Some(when), 2 + usize::from(year.is_some()))
            }
            [word, ..] => {
                let day = DAYS.iter().position(|(fr, en)| word == fr || word == en);
                (
                    day.map(|d| When::Weekday(d as i64))
                        .or_else(|| numeric(word)),
                    1,
                )
            }
            [] => break,
        };
        found.extend(when);
        at += used;
    }
    found
}

/// Mots en majuscule qui ne nomment personne.
fn common(word: &str) -> bool {
    matches!(
        word,
        "Il" | "Elle"
            | "On"
            | "Je"
            | "Tu"
            | "Nous"
            | "Vous"
            | "Ils"
            | "Elles"
            | "Qui"
            | "Ce"
            | "Cela"
            | "Ça"
            | "Le"
            | "La"
            | "Les"
            | "L"
            | "Un"
            | "Une"
            | "Des"
            | "Tout"
            | "Tous"
            | "Chacun"
            | "Personne"
            | "Quelqu"
            | "Équipe"
            | "He"
            | "She"
            | "I"
            | "We"
            | "They"
            | "You"
            | "It"
            | "Who"
            | "This"
            | "That"
            | "There"
            | "The"
            | "A"
            | "An"
            | "Everyone"
            | "Someone"
            | "Nobody"
            | "Team"
    )
}

/// Majuscule suivie d'au moins une minuscule : « PR » ou « API » ne sont pas des noms.
fn capitalized(word: &str) -> bool {
    let mut chars = word.chars();
    chars.next().is_some_and(char::is_uppercase)
        && chars.any(char::is_lowercase)
        && word.chars().all(|c| c.is_alphabetic() || c == '-')
}

/// Verbe qui confie une tâche à la personne qui le précède.
fn duty(verb: &str) -> bool {
    matches!(
        verb,
        "doit"
            | "doivent"
            | "va"
            | "vont"
            | "prend"
            | "prennent"
            | "prépare"
            | "préparent"
            | "will"
            | "must"
            | "should"
            | "shall"
            | "needs"
            | "relance"
            | "envoie"
            | "transmet"
            | "partage"
            | "vérifie"
            | "valide"
            | "contacte"
            | "appelle"
            | "rédige"
            | "écrit"
            | "relit"
            | "finit"
            | "termine"
            | "corrige"
            | "organise"
            | "présente"
            | "ajoute"
            | "met"
            | "fait"
            | "gère"
            | "sends"
            | "shares"
            | "checks"
            | "calls"
            | "writes"
            | "reviews"
            | "finishes"
            | "fixes"
            | "prepares"
            | "organizes"
            | "presents"
            | "adds"
            | "takes"
    ) || verb.chars().count() > 3 && (verb.ends_with("ra") || verb.ends_with("ront"))
}

/// Personne que la phrase désigne : « Valentin Porchet va… », « Alice et Bob doivent… ».
/// Simple suggestion, toujours affichée avec un « ? ».
pub fn owner(text: &str) -> Option<String> {
    let words = words(text);
    let mut found = BTreeSet::new();
    for (at, verb) in words.iter().enumerate() {
        // « Alice s'occupe de… »
        let reflexive = *verb == "s" && words.get(at + 1) == Some(&"occupe");
        if !duty(verb) && !reflexive {
            continue;
        }
        let named = |w: &&&str| capitalized(w) || matches!(**w, "et" | "and");
        let count = words[..at].iter().rev().take_while(named).count();
        let mut name = &words[at - count..at];
        // « Demain Alice enverra… » : le jour n'est pas dans le nom.
        while let Some((first, rest)) = name.split_first()
            && (matches!(*first, "et" | "and") || !dates(first).is_empty())
        {
            name = rest;
        }
        // « Le Worker doit… » désigne une chose, « Il doit… » personne de précis.
        if !name.is_empty() && !name.iter().any(|w| common(w)) && name.len() <= 7 {
            found.insert(name.join(" "));
        }
    }
    // Deux personnes pour deux verbes : ne pas choisir.
    if found.len() == 1 {
        found.pop_first()
    } else {
        None
    }
}

/// Noms cités, pour les proposer d'un clic. Un mot qui ouvre la phrase est gardé s'il précède
/// un autre nom : sa majuscule seule ne dit rien.
pub fn names(text: &str) -> Vec<String> {
    let mut out: Vec<String> = owner(text).into_iter().collect();
    for sentence in text.split(['.', '!', '?', '\n', ':', '«']) {
        let words = words(sentence);
        let mut at = 0;
        while at < words.len() {
            let count = words[at..]
                .iter()
                .take_while(|w| capitalized(w) && !common(w))
                .count();
            if count > 0 && (at > 0 || count > 1) {
                let name = words[at..at + count].join(" ");
                if count <= 3 && !out.iter().any(|n| n.contains(&name)) {
                    out.push(name);
                }
            }
            at += count.max(1);
        }
    }
    out
}

/// Valeur lue dans la note, encore marquée « ? » ou déjà confirmée.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field<T> {
    pub value: T,
    pub confirmed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    /// Octets de l'action dans la note, sans son dernier retour à la ligne.
    pub range: Range<usize>,
    /// Texte exact à cet endroit, pour ne jamais remplacer autre chose.
    pub raw: String,
    pub text: String,
    pub owner: Option<Field<String>>,
    /// Jour civil depuis le 1970-01-01.
    pub due: Option<Field<i64>>,
    pub done: bool,
    /// « Qui ? » : personne n'est proposé.
    pub unassigned: bool,
}

impl Action {
    pub fn pending(&self) -> bool {
        !self.done
            && (self.unassigned
                || self.owner.as_ref().is_some_and(|f| !f.confirmed)
                || self.due.as_ref().is_some_and(|f| !f.confirmed))
    }

    /// Remplace l'action dans la note, ou la retire avec `None`. Refuse si elle n'y est plus.
    pub fn replace(&self, note: &str, line: Option<&str>) -> Option<String> {
        let start = if note.get(self.range.clone()) == Some(&self.raw) {
            self.range.start
        } else {
            // Déplacée par une autre modification : la retrouver en début de ligne.
            note.match_indices(&self.raw)
                .map(|(at, _)| at)
                .find(|at| *at == 0 || note.as_bytes()[at - 1] == b'\n')?
        };
        let end = start + self.raw.len();
        let mut out = note[..start].to_owned();
        let rest = &note[end..];
        match line {
            Some(line) => {
                out.push_str(line);
                out.push_str(rest);
            }
            // Avec sa ligne, et la ligne vide qui la séparait de la suivante.
            None => {
                let rest = rest.strip_prefix('\n').unwrap_or(rest);
                let rest = if out.is_empty() || out.ends_with("\n\n") {
                    rest.strip_prefix('\n').unwrap_or(rest)
                } else {
                    rest
                };
                out.push_str(rest);
            }
        }
        Some(out)
    }
}

/// Écrit une action confirmée. Ses champs absents ne laissent aucune trace.
pub fn confirmed(text: &str, owner: &str, due: Option<i64>, done: bool) -> String {
    let clean = |s: &str| {
        s.replace(['*', '·'], " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let mut out = format!(
        "- [{}] {}",
        if done { 'x' } else { ' ' },
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    );
    let owner = clean(owner);
    if !owner.is_empty() {
        out.push_str(&format!("{SEPARATOR}**{owner}**"));
    }
    if let Some(due) = due {
        out.push_str(SEPARATOR);
        out.push_str(&iso(due));
    }
    out
}

/// Champs proposés, à la suite du texte d'une action du compte rendu.
pub fn suggested(owner: Option<&str>, due: Option<i64>) -> String {
    let mark = tr!("action-to-confirm");
    let mut out = format!("{SEPARATOR}{}{mark}", owner.unwrap_or(nobody()));
    if let Some(due) = due {
        out.push_str(&format!("{SEPARATOR}{}{mark}", iso(due)));
    }
    out
}

/// Actions de la note, dans l'ordre. `reference` est le jour de la note : il date les comptes
/// rendus d'avant ce format, qui écrivaient « demain ».
pub fn parse(note: &str, reference: i64) -> Vec<Action> {
    let mut out: Vec<Action> = Vec::new();
    let mut code = false;
    let mut start = 0;
    let mut previous: Option<(Range<usize>, &str)> = None;
    for full in note.split_inclusive('\n') {
        let line = full.trim_end_matches(['\n', '\r']);
        let range = start..start + line.len();
        start += full.len();
        if line.trim_start().starts_with("```") {
            code = !code;
            previous = None;
            continue;
        }
        if code {
            continue;
        }
        if let Some((item, text)) = previous.take()
            && let Some((owner, due)) = former_fields(line, reference)
        {
            let range = item.start..range.end;
            out.push(Action {
                raw: note[range.clone()].to_owned(),
                range,
                text: text.trim().to_owned(),
                unassigned: owner.is_none(),
                owner,
                due,
                done: false,
            });
            continue;
        }
        let Some(item) = line.strip_prefix("- ") else {
            continue;
        };
        let done = match item.get(..4) {
            Some("[ ] ") => false,
            Some("[x] " | "[X] ") => true,
            _ => {
                previous = Some((range, item));
                continue;
            }
        };
        let mut action = Action {
            raw: line.to_owned(),
            range,
            text: item[4..].trim().to_owned(),
            owner: None,
            due: None,
            done,
            unassigned: false,
        };
        read_fields(&mut action);
        if !action.text.is_empty() {
            out.push(action);
        }
    }
    out
}

/// Retire du texte ses champs de fin, de droite à gauche : l'échéance puis la personne.
fn read_fields(action: &mut Action) {
    while let Some((text, last)) = action.text.rsplit_once(SEPARATOR) {
        let asked = last.trim_end().strip_suffix('?').map(str::trim_end);
        let value = asked.unwrap_or(last.trim());
        let confirmed = asked.is_none();
        if text.trim().is_empty() {
            return;
        }
        if action.due.is_none()
            && let Some(day) = from_iso(value)
        {
            action.due = Some(Field {
                value: day,
                confirmed,
            });
        } else if confirmed
            && let Some(name) = value
                .strip_prefix("**")
                .and_then(|v| v.strip_suffix("**"))
                .filter(|n| !n.trim().is_empty())
        {
            action.owner = Some(Field {
                value: name.trim().into(),
                confirmed,
            });
        } else if !confirmed
            && value.chars().next().is_some_and(char::is_uppercase)
            && value.chars().count() <= 60
        {
            if Lang::ALL.into_iter().any(|l| with(l, || value == nobody())) {
                action.unassigned = true;
            } else {
                action.owner = Some(Field {
                    value: value.into(),
                    confirmed,
                });
            }
        } else {
            return;
        }
        action.text = text.trim_end().to_owned();
        if action.owner.is_some() || action.unassigned {
            return;
        }
    }
}

type Fields = (Option<Field<String>>, Option<Field<i64>>);

/// Seconde ligne des comptes rendus écrits avant ce format.
fn former_fields(line: &str, reference: i64) -> Option<Fields> {
    let line = line.trim();
    let (owner, due) = [
        ("Responsable · ", " · Échéance · ", " · À confirmer"),
        ("Owner · ", " · Due · ", " · To confirm"),
    ]
    .into_iter()
    .find_map(|(who, when, end)| line.strip_prefix(who)?.strip_suffix(end)?.split_once(when))?;
    let owner = (!matches!(owner, "non précisé" | "not specified")).then(|| Field {
        value: owner.to_owned(),
        confirmed: false,
    });
    let due = dates(due)
        .into_iter()
        .filter_map(|w| w.day(reference))
        .max()
        .map(|value| Field {
            value,
            confirmed: false,
        });
    Some((owner, due))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zveno_i18n::lang::{Lang, with};

    /// Vendredi 18 décembre 2026.
    const FRIDAY: i64 = 20_805;

    fn days(text: &str) -> Vec<String> {
        let mut days: Vec<_> = dates(text).iter().filter_map(|w| w.day(FRIDAY)).collect();
        days.sort();
        days.into_iter().map(iso).collect()
    }

    #[test]
    fn dates_dites_ramenees_a_un_jour() {
        assert_eq!(iso(FRIDAY), "2026-12-18");
        assert_eq!(weekday(FRIDAY), 4);
        for (text, expected) in [
            ("un test aujourd'hui", vec!["2026-12-18"]),
            ("un test aujourd’hui", vec!["2026-12-18"]),
            ("demain et après-demain", vec!["2026-12-19", "2026-12-20"]),
            ("the day after tomorrow", vec!["2026-12-20"]),
            // Dit un vendredi, « vendredi » est celui d'après.
            ("vendredi", vec!["2026-12-25"]),
            ("by Monday", vec!["2026-12-21"]),
            ("le 5 janvier", vec!["2027-01-05"]),
            ("le 1er mars 2027", vec!["2027-03-01"]),
            ("on January 5th", vec!["2027-01-05"]),
            ("le 19/12", vec!["2026-12-19"]),
            ("le 02/01/27", vec!["2027-01-02"]),
            ("2026-12-31", vec!["2026-12-31"]),
            ("le 31/02/2027, 24/7, 3 mai-fois, version 1-2", vec![]),
            ("rien", vec![]),
        ] {
            assert_eq!(days(text), expected, "{text}");
        }
        assert_eq!(day_number(2027, 2, 29), None);
        assert!(day_number(2028, 2, 29).is_some());
        for day in (-800_000..2_900_000).step_by(997) {
            let (y, m, d) = civil(day);
            if (1..=9999).contains(&y) {
                assert_eq!(day_number(y, m, d), Some(day));
            }
        }
    }

    #[test]
    fn personne_designee_ou_question() {
        for (text, expected) in [
            (
                "Valentin Porchet va ajouter des artefacts",
                Some("Valentin Porchet"),
            ),
            ("Kevin doit compléter son sprint", Some("Kevin")),
            ("Alice et Bob doivent relire", Some("Alice et Bob")),
            ("Demain Alice enverra le bilan", Some("Alice")),
            ("Alice s'occupe du support", Some("Alice")),
            ("Marc will send the notes", Some("Marc")),
            ("Paul relance le client", Some("Paul")),
            ("Relancer Paul", None),
            ("Il relance le client", None),
            ("L'équipe doit valider les tables", None),
            ("Le Worker doit redémarrer", None),
            ("On doit prévenir les clients", None),
            ("Envoyer un message", None),
            ("Membre identifié pour gérer le support", None),
            ("Alice doit écrire et Bob doit relire", None),
            ("API va changer", None),
        ] {
            assert_eq!(owner(text).as_deref(), expected, "{text}");
        }
        assert_eq!(
            names("Discuter avec Jason du split d'EPR. Demander à Lingodb et Marie Curie."),
            ["Jason", "Lingodb", "Marie Curie"]
        );
    }

    #[test]
    fn aller_retour_dans_la_note() {
        let line = |s: String| format!("- [ ] Relire · la note{s}");
        let note = format!(
            "# T\n\n{}\n{}\n{}\n- [x] Fait · **Bob**\n- Simple point\n```\n- [ ] code · Qui ?\n```\n",
            line(suggested(Some("Kevin"), Some(FRIDAY))),
            line(with(Lang::En, || suggested(None, None))),
            confirmed("Relire · la note", " *Zoé* · x ", Some(FRIDAY), false),
        );
        let found = parse(&note, 0);
        assert_eq!(found.len(), 4, "{found:#?}");
        assert!(found[..3].iter().all(|a| a.text == "Relire · la note"));
        assert!(found[0].pending() && found[1].pending() && found[1].unassigned);
        assert_eq!(found[0].due.as_ref().unwrap().value, FRIDAY);
        assert_eq!(found[2].owner.as_ref().unwrap().value, "Zoé x");
        assert!(!found[2].pending() && !found[3].pending() && found[3].done);
        for a in &found {
            assert_eq!(&note[a.range.clone()], a.raw);
        }
        // Une case ordinaire de l'utilisateur n'attend rien.
        assert!(!parse("- [ ] Acheter du pain", 0)[0].pending());
        assert!(!parse("- [ ] On garde · vraiment ?", 0)[0].pending());
    }

    #[test]
    fn remplacer_retirer_et_refuser() {
        let note = "Avant\n\n- [ ] Un · Qui ?\n\n- [ ] Deux · Qui ?\n\nAprès\n";
        let found = parse(note, 0);
        assert_eq!(
            found[0].replace(note, None).unwrap(),
            "Avant\n\n- [ ] Deux · Qui ?\n\nAprès\n"
        );
        let changed = found[0]
            .replace(note, Some(&confirmed("Un", "Zoé", None, false)))
            .unwrap();
        // La seconde s'est décalée : elle est retrouvée.
        let both = found[1].replace(&changed, Some("- [ ] Deux")).unwrap();
        assert_eq!(both, "Avant\n\n- [ ] Un · **Zoé**\n\n- [ ] Deux\n\nAprès\n");
        assert_eq!(found[0].replace(&both, None), None);
    }

    #[test]
    fn anciens_comptes_rendus_reconnus() {
        let note = "- Prévenir\n  Responsable · non précisé · Échéance · demain · À confirmer\n\n- Call\n  Owner · Alice · Due · not specified · To confirm\n";
        let found = parse(note, FRIDAY);
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(Action::pending));
        assert_eq!(found[0].text, "Prévenir");
        assert_eq!(iso(found[0].due.as_ref().unwrap().value), "2026-12-19");
        assert_eq!(found[1].owner.as_ref().unwrap().value, "Alice");
        let line = confirmed("Prévenir", "Moi", None, false);
        assert!(
            found[0]
                .replace(note, Some(&line))
                .unwrap()
                .starts_with("- [ ] Prévenir · **Moi**\n\n- Call\n  Owner")
        );
    }
}
