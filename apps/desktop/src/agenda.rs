//! B02 · Réunions prévues lues dans un agenda iCalendar (lien iCal secret de Google, Q6).
//!
//! Lecture seule. Le lien est un secret : il reste au trousseau et n'est jamais journalisé.
//! Le décodage couvre ce que Google exporte pour des réunions : heures UTC ou dans un fuseau
//! nommé, récurrences quotidiennes, hebdomadaires, mensuelles et annuelles (INTERVAL, COUNT,
//! UNTIL, BYDAY avec rang, BYMONTHDAY, BYMONTH, BYSETPOS),
//! exceptions (EXDATE), occurrences modifiées (RECURRENCE-ID) et annulations. Les journées
//! entières ne sont pas des réunions : elles sont ignorées. Une règle hors de cette liste ne
//! garde que sa première occurrence.
//!
//! Google exporte aussi les absences, le télétravail, les congés et les plages « occupé »,
//! sans marque qui les distingue. Un événement n'est une réunion que s'il réunit au moins une
//! autre personne ou porte un lien de visio, et si le propriétaire ne l'a pas décliné.
use carnet_core::t;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::time::Duration;

use jiff::civil::{Date, DateTime, Weekday};
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp, Zoned};

/// Taille maximale lue pour un agenda.
const MAX_BYTES: u64 = 8 * 1024 * 1024;
/// Occurrences examinées au plus par série, pour borner une règle mal formée.
const MAX_STEPS: usize = 5000;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Meeting {
    pub uid: String,
    pub title: String,
    pub start_utc_ms: i64,
    pub end_utc_ms: i64,
    pub location: Option<String>,
    /// Noms ou adresses des participants, tels que l'agenda les donne.
    pub attendees: Vec<String>,
    /// Description en texte simple, sans le bloc d'invitation Meet ni balises HTML.
    pub description: Option<String>,
    /// Lien de visio (Meet, Zoom, Teams), toujours en HTTPS.
    pub conference: Option<String>,
    /// Pièces jointes de l'événement, par exemple les notes de Gemini dans Google Docs.
    pub attachments: Vec<Attachment>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attachment {
    pub title: String,
    pub url: String,
}

impl Attachment {
    /// Compte rendu produit par Gemini (« Notes de Gemini », « Notes by Gemini »).
    pub fn is_gemini_notes(&self) -> bool {
        self.title.to_lowercase().contains("gemini")
    }
}

/// Lien `https://` sans espace ni caractère de contrôle, seul type ouvert par le carnet.
pub fn safe_link(url: &str) -> Option<String> {
    let url = url.trim();
    (url.starts_with("https://")
        && url.len() > 8
        && !url.chars().any(|c| c.is_whitespace() || c.is_control()))
    .then(|| url.to_owned())
}

/// Liens `https://` d'un texte, dans l'ordre, sans doublon.
pub fn links_in(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("https://") {
        let tail = &rest[i..];
        let end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')' | ']'))
            .unwrap_or(tail.len());
        let link = tail[..end].trim_end_matches(['.', ',', ';', ':']);
        if let Some(link) = safe_link(link)
            && !out.contains(&link)
        {
            out.push(link);
        }
        rest = &tail[end.max(8)..];
    }
    out
}

/// Lien de visio reconnu dans un texte libre (lieu, description).
fn conference_in(text: &str) -> Option<String> {
    links_in(text).into_iter().find(|l| is_conference(l))
}

/// Compare le vrai nom d'hôte : « https://autre.test/zoom.us/j/1 » n'est pas une visio.
fn is_conference(link: &str) -> bool {
    let Some(rest) = link.strip_prefix("https://") else {
        return false;
    };
    let (host, path) = rest.split_at(rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len()));
    let host = host.to_ascii_lowercase();
    match host.strip_suffix(":443").unwrap_or(&host) {
        "meet.google.com" => path.len() > 1 && path.starts_with('/'),
        "teams.microsoft.com" => path.starts_with("/l/meetup-join") || path.starts_with("/meet/"),
        "teams.live.com" => path.starts_with("/meet"),
        host => (host == "zoom.us" || host.ends_with(".zoom.us")) && path.starts_with("/j/"),
    }
}

/// Description lisible : retire le bloc d'invitation de Google Meet, les balises HTML et
/// les entités courantes. Bornée pour l'affichage.
pub fn clean_description(raw: &str) -> Option<String> {
    let mut text = raw.to_owned();
    // Bloc ajouté par Google entre deux lignes « -::~:~::~…::~:~::- ».
    if let (Some(a), Some(b)) = (text.find("-::~:~::~"), text.rfind("::~:~::-"))
        && a < b
    {
        text.replace_range(a..b + "::~:~::-".len(), "");
    }
    let mut plain = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(i) = rest.find('<') {
        plain.push_str(&rest[..i]);
        let Some(j) = rest[i..].find('>') else {
            plain.push_str(&rest[i..]);
            rest = "";
            break;
        };
        let tag = rest[i + 1..i + j].trim().to_ascii_lowercase();
        let tag = tag.trim_start_matches('/');
        if tag.starts_with("br")
            || tag.starts_with("p")
            || tag.starts_with("div")
            || tag.starts_with("ul")
            || tag.starts_with("ol")
        {
            plain.push('\n');
        } else if tag.starts_with("li") && !rest[i + 1..].starts_with('/') {
            plain.push_str("\n• ");
        }
        rest = &rest[i + j + 1..];
    }
    plain.push_str(rest);
    let plain = plain
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    let mut out = String::new();
    let mut blank = 0;
    for line in plain.lines().map(str::trim_end) {
        if line.trim().is_empty() {
            blank += 1;
            continue;
        }
        if !out.is_empty() {
            out.push_str(if blank > 0 { "\n\n" } else { "\n" });
        }
        blank = 0;
        out.push_str(line);
    }
    let out: String = out.trim().chars().take(4000).collect();
    (!out.is_empty()).then_some(out)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgendaError {
    /// Lien absent du trousseau ou adresse non HTTPS.
    Link,
    /// Réseau indisponible ou réponse inattendue.
    Fetch,
    /// Le serveur refuse le lien (401, 403, 404, 410) : adresse publique d'un agenda non
    /// partagé, adresse secrète réinitialisée ou désactivée par l'organisation.
    Refused,
    /// Contenu qui n'est pas un agenda iCalendar.
    /// Plus de 8 Mio.
    TooLarge,
    Format,
}

impl AgendaError {
    /// Code pour le journal, sans adresse.
    pub fn code(self) -> &'static str {
        match self {
            Self::Link => "lien_absent",
            Self::Fetch => "reseau",
            Self::Refused => "lien_refuse",
            Self::TooLarge => "trop_gros",
            Self::Format => "format",
        }
    }
}

/// Lit l'agenda par HTTPS, sans suivre de redirection ni lire de mandataire.
pub fn fetch(url: &str) -> Result<String, AgendaError> {
    if !url.starts_with("https://") || url.chars().any(char::is_control) {
        return Err(AgendaError::Link);
    }
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    let tls = TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .root_certs(RootCerts::WebPki)
        .build();
    let config = ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .max_redirects(0)
        .http_status_as_error(false)
        .proxy(None)
        .timeout_global(Some(Duration::from_secs(30)))
        .build();
    let agent = ureq::Agent::new_with_config(config);
    let mut response = agent.get(url).call().map_err(|_| AgendaError::Fetch)?;
    match response.status().as_u16() {
        200 => {}
        401 | 403 | 404 | 410 => return Err(AgendaError::Refused),
        _ => return Err(AgendaError::Fetch),
    }
    let mut body = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(MAX_BYTES + 1)
        .read_to_end(&mut body)
        .map_err(|_| AgendaError::Fetch)?;
    // Coupé, l'agenda perdrait des réunions sans rien signaler.
    if body.len() as u64 > MAX_BYTES {
        return Err(AgendaError::TooLarge);
    }
    let text = String::from_utf8(body).map_err(|_| AgendaError::Format)?;
    if !text.trim_start().starts_with("BEGIN:VCALENDAR") {
        return Err(AgendaError::Format);
    }
    Ok(text)
}

/// Propriété iCalendar : nom, paramètres, valeur.
#[derive(Debug)]
struct Prop {
    name: String,
    params: BTreeMap<String, String>,
    value: String,
}

/// Déplie les lignes repliées (RFC 5545 §3.1) puis découpe chaque propriété.
fn props(text: &str) -> Vec<Prop> {
    let mut lines: Vec<String> = Vec::new();
    for raw in text.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if let Some(rest) = line.strip_prefix([' ', '\t'])
            && let Some(last) = lines.last_mut()
        {
            last.push_str(rest);
        } else if !line.is_empty() {
            lines.push(line.to_owned());
        }
    }
    lines
        .into_iter()
        .filter_map(|line| {
            let (head, value) = split_unquoted(&line, ':')?;
            let mut parts = head.split(';');
            let name = parts.next()?.to_ascii_uppercase();
            let params = parts
                .filter_map(|p| p.split_once('='))
                .map(|(k, v)| (k.to_ascii_uppercase(), v.trim_matches('"').to_owned()))
                .collect();
            Some(Prop {
                name,
                params,
                value: value.to_owned(),
            })
        })
        .collect()
}

/// Premier séparateur hors guillemets (un paramètre peut contenir « : »).
fn split_unquoted(line: &str, sep: char) -> Option<(&str, &str)> {
    let mut quoted = false;
    for (i, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            c if c == sep && !quoted => return Some((&line[..i], &line[i + 1..])),
            _ => {}
        }
    }
    None
}

fn unescape(value: &str) -> String {
    unescape_with(value, ' ')
}

/// Texte sur plusieurs lignes : `\\n` devient un vrai saut de ligne.
fn unescape_lines(value: &str) -> String {
    unescape_with(value, '\n')
}

fn unescape_with(value: &str, newline: char) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n' | 'N') => out.push(newline),
                Some(other) => out.push(other),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Heure d'un événement : instant, ou `None` pour une journée entière.
fn instant(prop: &Prop, local: &TimeZone) -> Option<Zoned> {
    if prop.params.get("VALUE").map(String::as_str) == Some("DATE") || prop.value.len() < 15 {
        return None;
    }
    let v = prop.value.as_str();
    let n = |a: usize, b: usize| v.get(a..b)?.parse::<i16>().ok();
    let dt = DateTime::new(
        n(0, 4)?,
        n(4, 6)? as i8,
        n(6, 8)? as i8,
        n(9, 11)? as i8,
        n(11, 13)? as i8,
        n(13, 15)? as i8,
        0,
    )
    .ok()?;
    let tz = if v.ends_with('Z') {
        TimeZone::UTC
    } else if let Some(name) = prop.params.get("TZID") {
        // Un nom inconnu (par exemple un nom Windows) : heure locale du poste.
        TimeZone::get(name).unwrap_or_else(|_| local.clone())
    } else {
        local.clone()
    };
    dt.to_zoned(tz).ok()
}

#[derive(Debug, Default)]
struct Event {
    uid: String,
    title: String,
    start: Option<Zoned>,
    end: Option<Zoned>,
    location: Option<String>,
    attendees: Vec<String>,
    /// Personnes invitées, sans les salles : adresse en minuscules et invitation déclinée.
    guests: Vec<(String, bool)>,
    description: Option<String>,
    conference: Option<String>,
    attachments: Vec<Attachment>,
    cancelled: bool,
    rrule: Option<String>,
    exdates: Vec<Zoned>,
    recurrence_id: Option<Zoned>,
}

impl Event {
    fn conference(&self) -> Option<String> {
        self.conference.clone().or_else(|| {
            self.location
                .iter()
                .chain(&self.description)
                .find_map(|t| conference_in(t))
        })
    }

    /// `owners` : adresses des agendas lus. Vide si l'agenda a été renommé ; l'un des
    /// invités est alors supposé être le propriétaire.
    fn is_meeting(&self, owners: &BTreeSet<String>) -> bool {
        let mine = |who: &String| owners.contains(who);
        if self.guests.iter().any(|(who, no)| *no && mine(who)) {
            return false;
        }
        let others = self.guests.iter().filter(|(who, _)| !mine(who)).count();
        others > usize::from(owners.is_empty()) || self.conference().is_some()
    }
}

/// Google nomme l'agenda principal par l'adresse de son propriétaire.
fn owners(text: &str) -> BTreeSet<String> {
    props(text)
        .into_iter()
        .filter(|p| p.name == "X-WR-CALNAME" && p.value.contains('@'))
        .map(|p| p.value.trim().to_lowercase())
        .collect()
}

fn events(text: &str, local: &TimeZone) -> Result<Vec<Event>, AgendaError> {
    let all = props(text);
    if all.first().map(|p| (p.name.as_str(), p.value.as_str())) != Some(("BEGIN", "VCALENDAR")) {
        return Err(AgendaError::Format);
    }
    let mut out = Vec::new();
    let mut current: Option<Event> = None;
    // Profondeur dans un sous-composant (VALARM) : ses propriétés ne sont pas l'événement.
    let mut nested = 0;
    for p in all {
        match (p.name.as_str(), p.value.to_ascii_uppercase().as_str()) {
            ("BEGIN", "VEVENT") => current = Some(Event::default()),
            ("END", "VEVENT") => out.extend(current.take()),
            ("BEGIN", _) if current.is_some() => nested += 1,
            ("END", _) if current.is_some() && nested > 0 => nested -= 1,
            _ => {}
        }
        let Some(e) = current.as_mut().filter(|_| nested == 0) else {
            continue;
        };
        match p.name.as_str() {
            "UID" => e.uid = p.value.clone(),
            "SUMMARY" => e.title = unescape(&p.value),
            "LOCATION" if !p.value.is_empty() => e.location = Some(unescape(&p.value)),
            "DESCRIPTION" if !p.value.is_empty() => {
                e.description = Some(unescape_lines(&p.value));
            }
            "X-GOOGLE-CONFERENCE" => e.conference = safe_link(&p.value),
            "ATTACH" => {
                if let Some(url) = safe_link(&p.value) {
                    let title = p
                        .params
                        .get("FILENAME")
                        .map(|t| unescape(t).trim().to_owned())
                        .filter(|t| !t.is_empty())
                        .unwrap_or_else(|| t!("Pièce jointe", "Attachment").into());
                    e.attachments.push(Attachment { title, url });
                }
            }
            "DTSTART" => e.start = instant(&p, local),
            "DTEND" => e.end = instant(&p, local),
            "STATUS" => e.cancelled = p.value.eq_ignore_ascii_case("CANCELLED"),
            "RRULE" => e.rrule = Some(p.value.clone()),
            "RECURRENCE-ID" => e.recurrence_id = instant(&p, local),
            "EXDATE" => {
                for value in p.value.split(',') {
                    let one = Prop {
                        name: p.name.clone(),
                        params: p.params.clone(),
                        value: value.to_owned(),
                    };
                    e.exdates.extend(instant(&one, local));
                }
            }
            "ATTENDEE" => {
                let is = |key: &str, value: &str| {
                    p.params
                        .get(key)
                        .is_some_and(|v| v.eq_ignore_ascii_case(value))
                };
                if !is("CUTYPE", "RESOURCE") && !is("CUTYPE", "ROOM") {
                    let address = p.value.to_lowercase();
                    let address = address.trim_start_matches("mailto:").trim().to_owned();
                    e.guests.push((address, is("PARTSTAT", "DECLINED")));
                    let who = p
                        .params
                        .get("CN")
                        .cloned()
                        .unwrap_or_else(|| p.value.trim_start_matches("mailto:").to_owned());
                    if !who.is_empty() {
                        e.attendees.push(who);
                    }
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Freq {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

/// Règle de récurrence comprise (RFC 5545, sans les règles infra-journalières).
struct Rule {
    freq: Freq,
    interval: i64,
    count: Option<usize>,
    until: Option<Timestamp>,
    /// Jour et rang : 0 pour tous, 1 pour le premier, -1 pour le dernier.
    days: Vec<(i32, Weekday)>,
    /// Quantièmes, négatifs depuis la fin du mois.
    month_days: Vec<i32>,
    months: Vec<i32>,
    set_pos: Vec<i32>,
    week_start: Weekday,
}

fn rule(value: &str, local: &TimeZone) -> Option<Rule> {
    let mut parts: BTreeMap<String, String> = BTreeMap::new();
    for part in value.split(';') {
        if let Some((k, v)) = part.split_once('=') {
            parts.insert(k.to_ascii_uppercase(), v.to_ascii_uppercase());
        }
    }
    let freq = match parts.get("FREQ")?.as_str() {
        "DAILY" => Freq::Daily,
        "WEEKLY" => Freq::Weekly,
        "MONTHLY" => Freq::Monthly,
        "YEARLY" => Freq::Yearly,
        _ => return None,
    };
    // Mal comprendre une règle afficherait de fausses réunions : garder la première seule.
    if ["BYWEEKNO", "BYYEARDAY", "BYHOUR", "BYMINUTE", "BYSECOND"]
        .iter()
        .any(|k| parts.contains_key(*k))
    {
        return None;
    }
    let weekday = |s: &str| {
        Some(match s {
            "MO" => Weekday::Monday,
            "TU" => Weekday::Tuesday,
            "WE" => Weekday::Wednesday,
            "TH" => Weekday::Thursday,
            "FR" => Weekday::Friday,
            "SA" => Weekday::Saturday,
            "SU" => Weekday::Sunday,
            _ => return None,
        })
    };
    let day = |s: &str| {
        let (rank, name) = s.split_at_checked(s.len().checked_sub(2)?)?;
        let rank = if rank.is_empty() {
            0
        } else {
            rank.parse().ok()?
        };
        Some((rank, weekday(name)?))
    };
    let numbers = |key: &str| -> Option<Vec<i32>> {
        parts.get(key).map_or(Some(Vec::new()), |v| {
            v.split(',').map(|n| n.parse().ok()).collect()
        })
    };
    let until = parts.get("UNTIL").and_then(|u| {
        let p = Prop {
            name: "UNTIL".into(),
            params: BTreeMap::new(),
            value: if u.len() == 8 {
                format!("{u}T235959")
            } else {
                u.clone()
            },
        };
        instant(&p, local).map(|z| z.timestamp())
    });
    let set_pos = numbers("BYSETPOS")?;
    if !set_pos.is_empty() && matches!(freq, Freq::Daily | Freq::Weekly) {
        return None;
    }
    Some(Rule {
        freq,
        interval: parts
            .get("INTERVAL")
            .and_then(|i| i.parse().ok())
            .filter(|&i| i > 0)
            .unwrap_or(1),
        count: parts.get("COUNT").and_then(|c| c.parse().ok()),
        until,
        days: parts
            .get("BYDAY")
            .map_or(Some(Vec::new()), |d| d.split(',').map(day).collect())?,
        month_days: numbers("BYMONTHDAY")?,
        months: numbers("BYMONTH")?,
        set_pos,
        week_start: parts
            .get("WKST")
            .and_then(|d| weekday(d))
            .unwrap_or(Weekday::Monday),
    })
}

/// Rang `i` (à partir de 0) parmi `len`, compté depuis le début ou la fin. 0 : aucun.
fn ranked(rank: i32, i: usize, len: usize) -> bool {
    rank == i as i32 + 1 || rank == i as i32 - len as i32
}

impl Rule {
    fn allows_month(&self, date: Date) -> bool {
        self.months.is_empty() || self.months.contains(&i32::from(date.month()))
    }

    /// Jours retenus d'une période (mois ou année entière) dont les dates sont données.
    fn pick(&self, period: &[Date], first: Date) -> Vec<Date> {
        let len = period.len();
        period
            .iter()
            .enumerate()
            .filter(|&(i, date)| {
                let last = usize::from(date.days_in_month().unsigned_abs());
                let in_month = usize::from(date.day().unsigned_abs()) - 1;
                if self.days.is_empty() && self.month_days.is_empty() {
                    return date.day() == first.day();
                }
                let day = self.days.is_empty()
                    || self.days.iter().any(|&(rank, weekday)| {
                        date.weekday() == weekday
                            && (rank == 0
                                || rank == (i / 7) as i32 + 1
                                || rank == -(((len - 1 - i) / 7) as i32 + 1))
                    });
                day && (self.month_days.is_empty()
                    || self.month_days.iter().any(|&n| ranked(n, in_month, last)))
            })
            .map(|(_, date)| *date)
            .collect()
    }

    /// La période de l'étape `step` commence après `limit`.
    fn beyond(&self, first: Date, step: i64, limit: Date) -> bool {
        let n = step.saturating_mul(self.interval);
        let (from, span) = match self.freq {
            Freq::Daily => (first, Span::new().try_days(n)),
            Freq::Weekly => (first, Span::new().try_weeks(n - 1)),
            Freq::Monthly => (first.first_of_month(), Span::new().try_months(n)),
            Freq::Yearly => (first.first_of_year(), Span::new().try_years(n)),
        };
        span.ok()
            .and_then(|span| from.checked_add(span).ok())
            .is_none_or(|start| start > limit)
    }

    /// Dates de la règle à l'étape `step`, triées. `None` : fin du calendrier.
    fn dates(&self, first: Date, step: i64) -> Option<Vec<Date>> {
        let step = step.checked_mul(self.interval)?;
        let days = |from: Date, to: Date| -> Vec<Date> {
            from.series(Span::new().days(1))
                .take_while(|d| *d <= to)
                .collect()
        };
        let month = |m: Date| self.pick(&days(m, m.last_of_month()), first);
        let mut out = match self.freq {
            Freq::Daily => {
                let date = first.checked_add(Span::new().try_days(step).ok()?).ok()?;
                let kept = self.allows_month(date)
                    && (self.days.is_empty()
                        || self.days.iter().any(|(_, d)| *d == date.weekday()));
                return Some(if kept { vec![date] } else { Vec::new() });
            }
            Freq::Weekly => {
                let since = first.weekday().since(self.week_start);
                let week = first
                    .checked_sub(Span::new().days(i64::from(since)))
                    .ok()?
                    .checked_add(Span::new().try_weeks(step).ok()?)
                    .ok()?;
                days(week, week.checked_add(Span::new().days(6)).ok()?)
                    .into_iter()
                    .filter(|d| {
                        self.allows_month(*d)
                            && if self.days.is_empty() {
                                d.weekday() == first.weekday()
                            } else {
                                self.days.iter().any(|(_, day)| *day == d.weekday())
                            }
                    })
                    .collect()
            }
            Freq::Monthly => {
                let m = first
                    .first_of_month()
                    .checked_add(Span::new().try_months(step).ok()?)
                    .ok()?;
                if self.allows_month(m) {
                    month(m)
                } else {
                    Vec::new()
                }
            }
            Freq::Yearly => {
                let january = first
                    .first_of_year()
                    .checked_add(Span::new().try_years(step).ok()?)
                    .ok()?;
                if self.months.is_empty() && !self.days.is_empty() && self.month_days.is_empty() {
                    // « Le 20e lundi de l'année » : rang compté sur l'année entière.
                    self.pick(&days(january, january.last_of_year()), first)
                } else {
                    (0..12)
                        .filter_map(|n| january.checked_add(Span::new().months(n)).ok())
                        .filter(|m| {
                            if self.months.is_empty() && self.month_days.is_empty() {
                                m.month() == first.month()
                            } else {
                                self.allows_month(*m)
                            }
                        })
                        .flat_map(month)
                        .collect()
                }
            }
        };
        if !self.set_pos.is_empty() {
            let len = out.len();
            let mut i = 0;
            out.retain(|_| {
                i += 1;
                self.set_pos.iter().any(|&p| ranked(p, i - 1, len))
            });
        }
        Some(out)
    }
}

/// Débuts des occurrences d'une série, dans l'ordre, jusqu'à `to`.
fn occurrences(start: &Zoned, rule: &Rule, to: Timestamp) -> Vec<Zoned> {
    let tz = start.time_zone().clone();
    let first = start.datetime();
    let mut out = Vec::new();
    'series: for step in (0_i64..).take(MAX_STEPS) {
        let Some(candidates) = rule.dates(first.date(), step) else {
            break;
        };
        // Une période sans date (le 31 d'un mois court) ne prolonge pas la recherche.
        let limit = to.to_zoned(tz.clone()).date();
        if candidates.is_empty() && step > 0 && rule.beyond(first.date(), step, limit) {
            break;
        }
        for date in candidates {
            if date < first.date() {
                continue;
            }
            let Ok(zoned) = first
                .with()
                .date(date)
                .build()
                .and_then(|dt| dt.to_zoned(tz.clone()))
            else {
                continue;
            };
            if zoned.timestamp() > to
                || rule.until.is_some_and(|u| zoned.timestamp() > u)
                || rule.count.is_some_and(|c| out.len() >= c)
            {
                break 'series;
            }
            out.push(zoned);
        }
    }
    out
}

/// Réunions qui commencent entre `from_ms` et `to_ms`, triées par heure de début.
pub fn upcoming(text: &str, from_ms: i64, to_ms: i64) -> Result<Vec<Meeting>, AgendaError> {
    upcoming_in(text, from_ms, to_ms, &TimeZone::system())
}

/// Même calcul avec un fuseau local donné (essais).
pub fn upcoming_in(
    text: &str,
    from_ms: i64,
    to_ms: i64,
    local: &TimeZone,
) -> Result<Vec<Meeting>, AgendaError> {
    let from = Timestamp::from_millisecond(from_ms).map_err(|_| AgendaError::Format)?;
    let to = Timestamp::from_millisecond(to_ms).map_err(|_| AgendaError::Format)?;
    let all = events(text, local)?;
    let owners = owners(text);
    // Occurrences remplacées : (UID, instant d'origine).
    let replaced: BTreeSet<(String, i64)> = all
        .iter()
        .filter_map(|e| {
            Some((
                e.uid.clone(),
                e.recurrence_id.as_ref()?.timestamp().as_millisecond(),
            ))
        })
        .collect();
    let mut out = Vec::new();
    for e in &all {
        let Some(start) = &e.start else { continue };
        if e.cancelled || !e.is_meeting(&owners) {
            continue;
        }
        let length = e
            .end
            .as_ref()
            .map_or(0, |end| {
                end.timestamp().as_millisecond() - start.timestamp().as_millisecond()
            })
            .max(0);
        let starts = match (&e.rrule, &e.recurrence_id) {
            (Some(r), None) => match rule(r, local) {
                Some(rule) => occurrences(start, &rule, to),
                None => vec![start.clone()],
            },
            _ => vec![start.clone()],
        };
        let excluded: BTreeSet<i64> = e
            .exdates
            .iter()
            .map(|z| z.timestamp().as_millisecond())
            .collect();
        for s in starts {
            let ms = s.timestamp().as_millisecond();
            if s.timestamp() < from
                || s.timestamp() > to
                || excluded.contains(&ms)
                || (e.recurrence_id.is_none() && replaced.contains(&(e.uid.clone(), ms)))
            {
                continue;
            }
            out.push(Meeting {
                uid: e.uid.clone(),
                title: if e.title.trim().is_empty() {
                    t!("Réunion sans titre", "Untitled meeting").into()
                } else {
                    e.title.trim().to_owned()
                },
                start_utc_ms: ms,
                end_utc_ms: ms + length,
                location: e.location.clone(),
                attendees: e.attendees.clone(),
                description: e.description.as_deref().and_then(clean_description),
                conference: e.conference(),
                attachments: e.attachments.clone(),
            });
        }
    }
    out.sort_by(|a, b| (a.start_utc_ms, &a.uid).cmp(&(b.start_utc_ms, &b.uid)));
    Ok(out)
}

/// Réunions de l'ancienne copie qui précèdent le début du nouvel export, sous forme d'agenda à
/// ajouter au nouveau, et leur nombre. Dès ce début, le nouvel export fait foi : une réunion
/// annulée ou déplacée ne revient pas.
///
/// Google garde l'origine des séries même dans un export borné : seules les réunions simples
/// indiquent où il commence. Sans aucune réunion, il commence à `now_ms`.
pub fn past_only_in(
    old: &str,
    new: &str,
    now_ms: i64,
    local: &TimeZone,
) -> Result<(String, usize), AgendaError> {
    let recent = events(new, local)?;
    let first = |simple: bool| {
        recent
            .iter()
            .filter(|e| !simple || (e.rrule.is_none() && e.recurrence_id.is_none()))
            .filter_map(|e| Some(e.start.as_ref()?.timestamp()))
            .min()
    };
    let now = Timestamp::from_millisecond(now_ms).map_err(|_| AgendaError::Format)?;
    let limit = first(true).or_else(|| first(false)).unwrap_or(now);
    let known: BTreeSet<&str> = recent.iter().map(|e| e.uid.as_str()).collect();

    let mut kept = String::from("BEGIN:VCALENDAR\r\n");
    for owner in owners(old) {
        kept.push_str(&format!("X-WR-CALNAME:{owner}\r\n"));
    }
    let unfolded = old
        .replace("\r\n", "\n")
        .replace("\n ", "")
        .replace("\n\t", "");
    let mut block: Option<Vec<&str>> = None;
    for line in unfolded.lines() {
        if line.eq_ignore_ascii_case("BEGIN:VEVENT") {
            block = Some(Vec::new());
        } else if !line.eq_ignore_ascii_case("END:VEVENT") {
            if let Some(lines) = &mut block {
                lines.push(line);
            }
        } else if let Some(lines) = block.take() {
            let text = format!(
                "BEGIN:VCALENDAR\nBEGIN:VEVENT\n{}\nEND:VEVENT\nEND:VCALENDAR\n",
                lines.join("\n")
            );
            let Some(event) = events(&text, local)?.pop() else {
                continue;
            };
            let before = |z: &Option<Zoned>| z.as_ref().is_some_and(|z| z.timestamp() < limit);
            if known.contains(event.uid.as_str())
                || !(before(&event.start) || before(&event.recurrence_id))
            {
                continue;
            }
            kept.push_str("BEGIN:VEVENT\r\n");
            for line in lines {
                match line.split_once(':') {
                    Some((name, value)) if name.eq_ignore_ascii_case("RRULE") => {
                        kept.push_str(&format!("RRULE:{}", until(value, limit, local)));
                    }
                    _ => kept.push_str(line),
                }
                kept.push_str("\r\n");
            }
            if !before(&event.start) {
                // Occurrence passée déplacée après la limite : ni ici, ni à sa place d'origine.
                kept.push_str("STATUS:CANCELLED\r\n");
            }
            kept.push_str("END:VEVENT\r\n");
        }
    }
    kept.push_str("END:VCALENDAR\r\n");
    let count = upcoming_in(&kept, 0, limit.as_millisecond(), local)?.len();
    Ok((kept, count))
}

/// Règle arrêtée juste avant `limit`, sauf si elle finit déjà plus tôt.
fn until(value: &str, limit: Timestamp, local: &TimeZone) -> String {
    let last = limit.as_second() - 1;
    if rule(value, local)
        .and_then(|r| r.until)
        .is_some_and(|u| u.as_second() <= last)
    {
        return value.to_owned();
    }
    let last = Timestamp::from_second(last).unwrap_or(limit);
    let mut parts: Vec<&str> = value
        .split(';')
        .filter(|p| !p.to_ascii_uppercase().starts_with("UNTIL="))
        .collect();
    let end = last
        .to_zoned(TimeZone::UTC)
        .strftime("UNTIL=%Y%m%dT%H%M%SZ")
        .to_string();
    parts.push(&end);
    parts.join(";")
}

/// Prévenir quelques minutes avant le début.
pub const LEAD: Duration = Duration::from_secs(120);
/// Relecture de l'agenda.
const REFRESH: Duration = Duration::from_secs(600);
/// Période couverte par la liste « prochaines réunions ».
pub const HORIZON_MS: i64 = 36 * 3_600_000;
/// Passé gardé pour la vue calendrier et les notes reliées : deux ans.
pub const HISTORY_MS: i64 = 730 * 86_400_000;
/// Période à venir gardée pour la vue calendrier.
pub const CALENDAR_SPAN_MS: i64 = 42 * 86_400_000;
/// Entrée du trousseau qui garde le lien.
pub const LINK_ACCOUNT: &str = "agenda";

/// Origine de l'agenda : lien iCal du trousseau ou copie d'un export importé.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Link(String),
    File(std::path::PathBuf),
}

/// B06 · Réunion reliée à une note : identifiant, début et titre au moment du lien.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeetingLink {
    pub uid: String,
    pub start_utc_ms: i64,
    pub title: String,
}

impl MeetingLink {
    pub fn of(meeting: &Meeting) -> Self {
        Self {
            uid: meeting.uid.clone(),
            start_utc_ms: meeting.start_utc_ms,
            title: meeting.title.clone(),
        }
    }

    /// Réunion correspondante dans l'agenda lu, même après un nouvel import :
    /// même identifiant et même début ; sinon même titre, ou même identifiant, au début le
    /// plus proche dans les 12 heures (réunion déplacée ou recréée).
    pub fn resolve<'a>(&self, meetings: &'a [Meeting]) -> Option<&'a Meeting> {
        if let Some(m) = meetings
            .iter()
            .find(|m| m.uid == self.uid && m.start_utc_ms == self.start_utc_ms)
        {
            return Some(m);
        }
        let title = same_title_key(&self.title);
        meetings
            .iter()
            .map(|m| ((m.start_utc_ms - self.start_utc_ms).abs(), m))
            .filter(|(gap, _)| *gap <= 12 * 3_600_000)
            .filter(|(_, m)| m.uid == self.uid || same_title_key(&m.title) == title)
            .min_by_key(|(gap, _)| *gap)
            .map(|(_, m)| m)
    }
}

fn same_title_key(title: &str) -> String {
    title.trim().to_lowercase()
}

/// Réunions à proposer pour relier une note créée à `note_utc_ms` : celles du même titre
/// d'abord, puis les plus proches dans le temps, sur un jour avant ou après.
pub fn suggestions<'a>(title: &str, note_utc_ms: i64, meetings: &'a [Meeting]) -> Vec<&'a Meeting> {
    let key = same_title_key(title);
    let mut found: Vec<&Meeting> = meetings
        .iter()
        .filter(|m| (m.start_utc_ms - note_utc_ms).abs() <= 86_400_000)
        .collect();
    found.sort_by_key(|m| {
        (
            same_title_key(&m.title) != key,
            (m.start_utc_ms - note_utc_ms).abs(),
        )
    });
    found.truncate(8);
    found
}

/// Ce que l'interface affiche.
#[derive(Clone, Debug, Default)]
pub struct AgendaView {
    /// Lien présent au trousseau ou export importé.
    pub linked: bool,
    /// Date de l'export importé, quand l'agenda vient d'un fichier.
    pub imported_utc_ms: Option<i64>,
    /// Un lien iCal est rangé au trousseau.
    pub link: bool,
    /// Le lien a échoué ; l'export importé a pu prendre le relais.
    pub link_error: Option<AgendaError>,
    /// Triées par début. Partagées : l'interface les relit à chaque image.
    pub meetings: std::sync::Arc<[Meeting]>,
    pub error: Option<AgendaError>,
    /// Heure de la dernière lecture réussie.
    pub fetched_utc_ms: Option<i64>,
}

/// Lecture de l'agenda en arrière-plan et notifications du bureau.
pub struct Watcher {
    view: std::sync::Arc<std::sync::Mutex<AgendaView>>,
    reload: std::sync::mpsc::Sender<()>,
    /// Réunion choisie dans une notification : préparer sa note.
    pub prepare: std::sync::mpsc::Receiver<Meeting>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Watcher {
    /// `source` donne les origines à essayer dans l'ordre : lien du trousseau, puis export
    /// importé. La première lisible l'emporte. `notify` réveille l'interface.
    pub fn start(
        source: impl Fn() -> Vec<Source> + Send + 'static,
        notify: impl Fn() + Send + 'static,
    ) -> Self {
        use std::sync::atomic::AtomicBool;
        use std::sync::mpsc::channel;
        use std::sync::{Arc, Mutex};
        let view = Arc::new(Mutex::new(AgendaView::default()));
        let (reload, reloads) = channel();
        let (chosen, prepare) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let view = view.clone();
            let stop = stop.clone();
            std::thread::Builder::new()
                .name("agenda".into())
                .spawn(move || watch(source, notify, view, reloads, chosen, stop))
                .ok()
        };
        Self {
            view,
            reload,
            prepare,
            stop,
            thread,
        }
    }

    pub fn view(&self) -> AgendaView {
        self.view.lock().map(|v| v.clone()).unwrap_or_default()
    }

    /// Relire le lien et l'agenda tout de suite, par exemple après un nouveau lien.
    pub fn reload(&self) {
        let _ = self.reload.send(());
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = self.reload.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// Réunions à annoncer maintenant : début dans moins de `lead`, pas encore commencées
/// depuis plus de cinq minutes, jamais annoncées.
pub fn due<'a>(
    meetings: &'a [Meeting],
    now_ms: i64,
    lead: Duration,
    announced: &BTreeSet<(String, i64)>,
) -> Vec<&'a Meeting> {
    let lead = lead.as_millis() as i64;
    meetings
        .iter()
        .filter(|m| {
            m.start_utc_ms - lead <= now_ms
                && now_ms < m.start_utc_ms + 5 * 60_000
                && !announced.contains(&(m.uid.clone(), m.start_utc_ms))
        })
        .collect()
}

fn watch(
    source: impl Fn() -> Vec<Source>,
    notify: impl Fn(),
    view: std::sync::Arc<std::sync::Mutex<AgendaView>>,
    reloads: std::sync::mpsc::Receiver<()>,
    chosen: std::sync::mpsc::Sender<Meeting>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    use std::sync::atomic::Ordering;
    let bus = dbus::blocking::LocalConnection::new_session().ok();
    // Notifications envoyées : identifiant du bureau → réunion.
    let sent: std::rc::Rc<std::cell::RefCell<BTreeMap<u32, Meeting>>> = Default::default();
    let clicked: std::rc::Rc<std::cell::RefCell<Vec<u32>>> = Default::default();
    if let Some(bus) = &bus {
        let clicked = clicked.clone();
        let rule =
            dbus::message::MatchRule::new_signal("org.freedesktop.Notifications", "ActionInvoked");
        let _ = bus.add_match(rule, move |(id, _action): (u32, String), _, _| {
            clicked.borrow_mut().push(id);
            true
        });
    }
    let mut announced: BTreeSet<(String, i64)> = BTreeSet::new();
    let mut url: Option<Vec<Source>> = None;
    let mut next_fetch = std::time::Instant::now();
    let mut meetings: std::sync::Arc<[Meeting]> = Default::default();
    loop {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let forced = reloads.try_recv().is_ok();
        if forced {
            url = None;
        }
        if url.is_none() {
            url = Some(source());
            next_fetch = std::time::Instant::now();
        }
        if std::time::Instant::now() >= next_fetch {
            next_fetch = std::time::Instant::now() + REFRESH;
            let now = now_ms();
            let sources = url.as_deref().unwrap_or_default();
            let read = |source: &Source| {
                match source {
                    Source::Link(u) => fetch(u),
                    Source::File(path) => crate::agenda_file::read(path),
                }
                .and_then(|text| upcoming(&text, now - HISTORY_MS, now + CALENDAR_SPAN_MS))
            };
            let mut link_error = None;
            let mut result = Err(AgendaError::Link);
            let mut used = None;
            for source in sources {
                let start = std::time::Instant::now();
                let outcome = read(source);
                let origin = match source {
                    Source::Link(_) => "lien",
                    Source::File(_) => "export",
                };
                let fields = [("source", origin.into()), ("duree", start.elapsed().into())];
                match &outcome {
                    Ok(found) => crate::log::info(
                        "agenda.lecture",
                        &[fields[0], fields[1], ("reunions", found.len().into())],
                    ),
                    Err(e) => crate::log::warn(
                        "agenda.echec",
                        &[fields[0], fields[1], ("cause", e.code().into())],
                    ),
                }
                match outcome {
                    Ok(found) => {
                        result = Ok(found);
                        used = Some(source);
                        break;
                    }
                    Err(e) => {
                        if matches!(source, Source::Link(_)) {
                            link_error = Some(e);
                        }
                        result = Err(e);
                    }
                }
            }
            if let Ok(mut v) = view.lock() {
                v.linked = !sources.is_empty();
                v.link = sources.iter().any(|s| matches!(s, Source::Link(_)));
                v.link_error = link_error;
                v.imported_utc_ms = match used {
                    Some(Source::File(path)) => crate::agenda_file::imported_utc_ms(path),
                    _ => None,
                };
                match result {
                    Ok(found) => {
                        meetings = found.into();
                        v.meetings = meetings.clone();
                        v.error = None;
                        v.fetched_utc_ms = Some(now);
                    }
                    Err(e) => v.error = (!sources.is_empty()).then_some(e),
                }
            }
            notify();
        }
        let now = now_ms();
        for meeting in due(&meetings, now, LEAD, &announced) {
            announced.insert((meeting.uid.clone(), meeting.start_utc_ms));
            if let Some(bus) = &bus
                && let Some(id) = announce(bus, meeting, now)
            {
                sent.borrow_mut().insert(id, meeting.clone());
            }
        }
        if let Some(bus) = &bus {
            let _ = bus.process(Duration::from_millis(500));
        } else {
            std::thread::sleep(Duration::from_millis(500));
        }
        for id in clicked.borrow_mut().drain(..) {
            if let Some(meeting) = sent.borrow_mut().remove(&id)
                && chosen.send(meeting).is_ok()
            {
                notify();
            }
        }
    }
}

/// Notification du bureau. Elle propose de préparer la note, sans rien démarrer.
fn announce(bus: &dbus::blocking::LocalConnection, meeting: &Meeting, now_ms: i64) -> Option<u32> {
    let minutes = ((meeting.start_utc_ms - now_ms) / 60_000).max(0);
    let summary = if minutes == 0 {
        carnet_core::tf!("{} commence", "{} is starting", meeting.title)
    } else {
        carnet_core::tf!(
            "{} dans {minutes} min",
            "{} in {minutes} min",
            meeting.title
        )
    };
    let body = t!(
        "Préparer la note et choisir les sources. Rien n'est enregistré sans votre accord.",
        "Prepare the note and choose the sources. Nothing is recorded without your consent."
    );
    crate::notify::send(
        bus,
        &summary,
        body,
        "x-office-calendar-symbolic",
        &[
            ("default", t!("Préparer la note", "Prepare note")),
            ("preparer", t!("Préparer la note", "Prepare note")),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(s: &str) -> i64 {
        s.parse::<Timestamp>().unwrap().as_millisecond()
    }

    const ICS: &str = "BEGIN:VCALENDAR\r
VERSION:2.0\r
BEGIN:VEVENT\r
UID:unique@fictif\r
SUMMARY:Point programme\\, plan\r
DTSTART:20261221T090000Z\r
DTEND:20261221T093000Z\r
LOCATION:Salle Atlas\r
ATTENDEE;CN=\"Alice Fictive\";ROLE=REQ-PARTICIPANT:mailto:alice@exemple.invalid\r
ATTENDEE:mailto:bob@exemple.invalid\r
BEGIN:VALARM\r
SUMMARY:Rappel\r
END:VALARM\r
END:VEVENT\r
BEGIN:VEVENT\r
UID:hebdo@fictif\r
SUMMARY:Hebdo équipe avec un titre assez long pour être\r
  replié\r
DTSTART;TZID=Europe/Paris:20261019T140000\r
DTEND;TZID=Europe/Paris:20261019T150000\r
RRULE:FREQ=WEEKLY;BYDAY=MO,TH;UNTIL=20270101T000000Z\r
EXDATE;TZID=Europe/Paris:20261224T140000\r
ATTENDEE:mailto:alice@exemple.invalid\r
ATTENDEE:mailto:bob@exemple.invalid\r
END:VEVENT\r
BEGIN:VEVENT\r
UID:hebdo@fictif\r
RECURRENCE-ID;TZID=Europe/Paris:20261221T140000\r
SUMMARY:Hebdo déplacé\r
DTSTART;TZID=Europe/Paris:20261221T160000\r
DTEND;TZID=Europe/Paris:20261221T170000\r
ATTENDEE:mailto:alice@exemple.invalid\r
ATTENDEE:mailto:bob@exemple.invalid\r
END:VEVENT\r
BEGIN:VEVENT\r
UID:annulee@fictif\r
SUMMARY:Annulée\r
STATUS:CANCELLED\r
DTSTART:20261222T100000Z\r
END:VEVENT\r
BEGIN:VEVENT\r
UID:journee@fictif\r
SUMMARY:Congés\r
DTSTART;VALUE=DATE:20261222\r
END:VEVENT\r
END:VCALENDAR\r
";

    #[test]
    fn reunions_de_la_semaine_avec_recurrence_exception_et_annulation() {
        let paris = TimeZone::get("Europe/Paris").unwrap();
        let got = upcoming_in(
            ICS,
            ms("2026-12-21T00:00:00Z"),
            ms("2026-12-29T00:00:00Z"),
            &paris,
        )
        .unwrap();
        let summary: Vec<_> = got
            .iter()
            .map(|m| (m.title.as_str(), m.start_utc_ms))
            .collect();
        assert_eq!(
            summary,
            [
                ("Point programme, plan", ms("2026-12-21T09:00:00Z")),
                // L'occurrence du lundi 21 à 14 h est déplacée à 16 h (heure d'hiver, UTC+1).
                ("Hebdo déplacé", ms("2026-12-21T15:00:00Z")),
                // Jeudi 24 exclu, lundi 28 conservé.
                (
                    "Hebdo équipe avec un titre assez long pour être replié",
                    ms("2026-12-28T13:00:00Z")
                ),
            ]
        );
        assert_eq!(got[0].location.as_deref(), Some("Salle Atlas"));
        assert_eq!(got[0].attendees, ["Alice Fictive", "bob@exemple.invalid"]);
        assert_eq!(got[0].end_utc_ms - got[0].start_utc_ms, 30 * 60_000);
    }

    #[test]
    fn changement_d_heure_garde_l_heure_locale() {
        let paris = TimeZone::get("Europe/Paris").unwrap();
        // Lundi 19 octobre à 14 h (UTC+2), puis lundi 26 octobre à 14 h (UTC+1).
        let got = upcoming_in(
            ICS,
            ms("2026-10-19T00:00:00Z"),
            ms("2026-10-27T00:00:00Z"),
            &paris,
        )
        .unwrap();
        let starts: Vec<_> = got
            .iter()
            .filter(|m| m.uid == "hebdo@fictif")
            .map(|m| m.start_utc_ms)
            .collect();
        assert_eq!(
            starts,
            [
                ms("2026-10-19T12:00:00Z"),
                ms("2026-10-22T12:00:00Z"),
                ms("2026-10-26T13:00:00Z")
            ]
        );
    }

    #[test]
    fn contenu_qui_n_est_pas_un_agenda() {
        assert_eq!(upcoming("<html>", 0, 1).unwrap_err(), AgendaError::Format);
        assert_eq!(
            fetch("http://exemple.invalid/a.ics"),
            Err(AgendaError::Link)
        );
    }

    #[test]
    fn visio_documents_et_description_d_un_export_google() {
        let text = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:visio@fictif\r\nSUMMARY:Point fictif\r\n\
DTSTART:20261221T130000Z\r\nDTEND:20261221T133000Z\r\n\
DESCRIPTION:Ordre du jour :<br><ul><li>Budget</li><li>Planning &amp; suite</li></ul>\r\n \
Voir https://exemple.test/doc.\\n\\n-::~:~::~:~:~:~:~::~:~::-\\nRejoindre avec Google M\r\n \
eet : https://meet.google.com/abc-defg-hij\\n-::~:~::~:~:~:~:~::~:~::-\r\n\
X-GOOGLE-CONFERENCE:https://meet.google.com/abc-defg-hij\r\n\
ATTACH;FILENAME=Notes de Gemini;FMTTYPE=application/vnd.google-apps.document:https://docs.google.com/document/d/fictif/edit\r\n\
ATTACH;FILENAME=Piège:javascript:alert(1)\r\n\
END:VEVENT\r\nBEGIN:VEVENT\r\nUID:zoom@fictif\r\nSUMMARY:Zoom fictif\r\n\
DTSTART:20261221T150000Z\r\nDTEND:20261221T153000Z\r\n\
DESCRIPTION:Lien : https://exemple.zoom.us/j/123?pwd=x\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let found = upcoming_in(
            text,
            ms("2026-12-21T00:00:00Z"),
            ms("2026-12-22T00:00:00Z"),
            &TimeZone::UTC,
        )
        .unwrap();
        let point = &found[0];
        assert_eq!(
            point.conference.as_deref(),
            Some("https://meet.google.com/abc-defg-hij")
        );
        assert_eq!(
            point.description.as_deref(),
            Some("Ordre du jour :\n\n• Budget\n• Planning & suite\nVoir https://exemple.test/doc.")
        );
        // Seuls les liens HTTPS sont gardés comme documents.
        assert_eq!(point.attachments.len(), 1);
        assert!(point.attachments[0].is_gemini_notes());
        assert_eq!(
            links_in(point.description.as_deref().unwrap()),
            ["https://exemple.test/doc"]
        );
        // Sans propriété de visio, le lien est repris dans la description.
        assert_eq!(
            found[1].conference.as_deref(),
            Some("https://exemple.zoom.us/j/123?pwd=x")
        );
    }

    #[test]
    fn hote_de_visio_verifie() {
        for yes in [
            "https://meet.google.com/abc-defg-hij",
            "https://zoom.us/j/1",
            "https://Exemple.ZOOM.us/j/1?pwd=x",
            "https://teams.microsoft.com/l/meetup-join/19",
            "https://teams.live.com/meet/9",
        ] {
            assert!(is_conference(yes), "{yes}");
        }
        for no in [
            "https://autre.test/zoom.us/j/1",
            "https://autre.test/?u=https://meet.google.com/abc",
            "https://fauxzoom.us/j/1",
            "https://zoom.us.autre.test/j/1",
            "https://zoom.us@autre.test/j/1",
            "https://autre.test\\.zoom.us/j/1",
            "https://meet.google.com",
        ] {
            assert!(!is_conference(no), "{no}");
        }
    }

    #[test]
    fn recurrences_mensuelles_et_annuelles() {
        let dates = |start: &str, rrule: &str, to: &str| -> Vec<String> {
            let start = format!("{start}[Europe/Paris]").parse::<Zoned>().unwrap();
            let rule = rule(rrule, &TimeZone::UTC).unwrap();
            let to = Timestamp::from_millisecond(ms(to)).unwrap();
            occurrences(&start, &rule, to)
                .iter()
                .map(|z| {
                    // L'heure locale ne bouge pas au changement d'heure.
                    assert_eq!(z.hour(), 10);
                    z.date().to_string()
                })
                .collect()
        };
        let end = "2027-06-30T00:00:00Z";
        for (start, rrule, expected) in [
            // Premier mardi du mois, à travers le changement d'année.
            (
                "2026-11-03T10:00",
                "FREQ=MONTHLY;BYDAY=1TU;COUNT=4",
                &["2026-11-03", "2026-12-01", "2027-01-05", "2027-02-02"][..],
            ),
            // Dernier vendredi, écrit des deux façons.
            (
                "2026-10-30T10:00",
                "FREQ=MONTHLY;BYDAY=-1FR;COUNT=3",
                &["2026-10-30", "2026-11-27", "2026-12-25"],
            ),
            (
                "2026-10-30T10:00",
                "FREQ=MONTHLY;BYDAY=FR;BYSETPOS=-1;COUNT=3",
                &["2026-10-30", "2026-11-27", "2026-12-25"],
            ),
            // Un mois sans 31 est sauté, pas ramené au 30.
            (
                "2027-01-31T10:00",
                "FREQ=MONTHLY;UNTIL=20270601",
                &["2027-01-31", "2027-03-31", "2027-05-31"],
            ),
            (
                "2027-01-31T10:00",
                "FREQ=MONTHLY;BYMONTHDAY=-1;COUNT=3",
                &["2027-01-31", "2027-02-28", "2027-03-31"],
            ),
            // Dernier jour ouvré, tous les deux mois.
            (
                "2027-01-29T10:00",
                "FREQ=MONTHLY;INTERVAL=2;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1",
                &["2027-01-29", "2027-03-31", "2027-05-31"],
            ),
            ("2024-02-29T10:00", "FREQ=YEARLY;COUNT=1", &["2024-02-29"]),
            (
                "2025-06-12T10:00",
                "FREQ=YEARLY",
                &["2025-06-12", "2026-06-12", "2027-06-12"],
            ),
            (
                "2025-03-30T10:00",
                "FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU",
                &["2025-03-30", "2026-03-29", "2027-03-28"],
            ),
            // Vingtième lundi de l'année.
            (
                "2025-05-19T10:00",
                "FREQ=YEARLY;BYDAY=20MO",
                &["2025-05-19", "2026-05-18", "2027-05-17"],
            ),
            // La semaine peut commencer le dimanche.
            (
                "2026-12-06T10:00",
                "FREQ=WEEKLY;INTERVAL=2;WKST=SU;BYDAY=SU,MO;COUNT=4",
                &["2026-12-06", "2026-12-07", "2026-12-20", "2026-12-21"],
            ),
        ] {
            assert_eq!(dates(start, rrule, end), expected, "{rrule}");
        }
        // 29 février : les années ordinaires sont sautées.
        assert_eq!(
            dates("2024-02-29T10:00", "FREQ=YEARLY", "2032-12-31T00:00:00Z"),
            ["2024-02-29", "2028-02-29", "2032-02-29"]
        );
        // Une date impossible n'use pas toutes les étapes.
        let started = std::time::Instant::now();
        let never = "FREQ=MONTHLY;BYMONTH=2;BYMONTHDAY=30";
        assert!(dates("2026-01-30T10:00", never, end).is_empty());
        assert!(started.elapsed() < Duration::from_millis(500));
        for unknown in [
            "FREQ=HOURLY",
            "FREQ=YEARLY;BYWEEKNO=20",
            "FREQ=MONTHLY;BYDAY=XX",
        ] {
            assert!(rule(unknown, &TimeZone::UTC).is_none(), "{unknown}");
        }
    }

    #[test]
    fn passe_conserve_avant_le_debut_du_nouvel_export() {
        let event = |uid: &str, start: &str, extra: &str| {
            format!(
                "BEGIN:VEVENT\r\nUID:{uid}\r\nSUMMARY:{uid}\r\nDTSTART:{start}00Z\r\nATTENDEE:mail\r\n to:moi@exemple.test\r\nATTENDEE:mailto:alice@exemple.test\r\n{extra}END:VEVENT\r\n"
            )
        };
        let calendar = |list: &[String]| {
            format!(
                "BEGIN:VCALENDAR\r\nX-WR-CALNAME:moi@exemple.test\r\n{}END:VCALENDAR\r\n",
                list.concat()
            )
        };
        let weekly = "RRULE:FREQ=WEEKLY;COUNT=20\r\n";
        let old = calendar(&[
            event("ancienne", "20261005T0900", ""),
            event("annulee depuis", "20261215T0900", ""),
            event("deplacee", "20261006T0900", ""),
            // Lundis à partir du 5 octobre, dont un déplacé après la limite.
            event("serie finie", "20261005T1400", weekly),
            event(
                "serie finie",
                "20261215T1000",
                "RECURRENCE-ID:20261012T140000Z\r\n",
            ),
            event("serie connue", "20261005T1600", weekly),
        ]);
        let new = calendar(&[
            event("premiere", "20261102T0900", ""),
            event("deplacee", "20261210T0900", ""),
            // Origine antérieure à l'export : ne doit pas en fixer le début.
            event("serie connue", "20261005T1600", weekly),
        ]);
        let seen = |text: &str| -> Vec<(String, String)> {
            let (from, to) = (ms("2026-01-01T00:00:00Z"), ms("2026-12-31T00:00:00Z"));
            upcoming_in(text, from, to, &TimeZone::UTC)
                .unwrap()
                .into_iter()
                .filter(|m| m.uid != "serie connue")
                .map(|m| {
                    let day = Timestamp::from_millisecond(m.start_utc_ms).unwrap();
                    (m.uid, day.to_string()[..10].to_owned())
                })
                .collect()
        };
        let merge = |old: &str, new: &str| {
            let (past, n) = past_only_in(old, new, 0, &TimeZone::UTC).unwrap();
            (format!("{new}{past}"), n)
        };
        let (merged, count) = merge(&old, &new);
        let expected = [
            ("ancienne", "2026-10-05"),
            ("serie finie", "2026-10-05"),
            ("serie finie", "2026-10-19"),
            ("serie finie", "2026-10-26"),
            ("premiere", "2026-11-02"),
            ("deplacee", "2026-12-10"),
        ]
        .map(|(a, b)| (a.to_owned(), b.to_owned()));
        assert_eq!(seen(&merged), expected);
        assert_eq!(count, 4);
        // Le même import répété ne change rien, le passé reste après un export plus tardif.
        assert_eq!(seen(&merge(&merged, &new).0), expected);
        let later = calendar(&[event("suivante", "20261201T0900", "")]);
        let (merged, _) = merge(&merged, &later);
        assert_eq!(seen(&merged)[..5], expected[..5]);
        // Un export complet plus ancien refait foi sur toute sa période.
        let full = calendar(&[event("debut", "20260901T0900", "")]);
        assert_eq!(seen(&merge(&merged, &full).0).len(), 1);
    }

    /// Formes relevées dans un export Google, contenu fictif.
    #[test]
    fn absences_teletravail_et_invitations_declinees_ne_sont_pas_des_reunions() {
        const ME: &str = "ATTENDEE;CUTYPE=INDIVIDUAL;PARTSTAT=ACCEPTED:mailto:Moi@exemple.test\n";
        const NO: &str = "ATTENDEE;CUTYPE=INDIVIDUAL;PARTSTAT=DECLINED:mailto:moi@exemple.test\n";
        const ALICE: &str = "ATTENDEE;PARTSTAT=DECLINED:mailto:alice@exemple.test\n";
        const ROOM: &str = "ATTENDEE;CUTYPE=RESOURCE:mailto:salle@resource.exemple.test\n";
        const MEET: &str = "X-GOOGLE-CONFERENCE:https://meet.google.com/abc-defg-hij\n";
        let event = |uid: &str, hour: u8, extra: &str| {
            format!(
                "BEGIN:VEVENT\nUID:{uid}\nSUMMARY:{uid}\nDTSTART:20261223T{hour:02}0000Z\n\
                 DTEND:20261223T{hour:02}3000Z\n{extra}END:VEVENT\n"
            )
        };
        let calendar = |name: &str| {
            let list = [
                event("Absent", 8, ""),
                event("Congé posé par un outil", 9, ME),
                event("Télétravail", 10, &format!("{ME}TRANSP:TRANSPARENT\n")),
                event("Salle réservée seul", 11, &format!("{ME}{ROOM}")),
                event("Point déclinée par moi", 12, &format!("{NO}{ALICE}{MEET}")),
                event("Point présentiel", 13, &format!("{ME}{ALICE}")),
                event("Visio sans invité", 14, MEET),
                event(
                    "Atelier",
                    15,
                    &format!("{ME}{ALICE}{MEET}RRULE:FREQ=DAILY;COUNT=2\n"),
                ),
                // Une seule occurrence déclinée : la série continue sans elle.
                event(
                    "Atelier",
                    15,
                    &format!("{NO}{ALICE}{MEET}RECURRENCE-ID:20261223T150000Z\n"),
                ),
            ];
            format!(
                "BEGIN:VCALENDAR\nX-WR-CALNAME:{name}\n{}END:VCALENDAR\n",
                list.concat()
            )
        };
        let titles = |name: &str| -> Vec<(String, i64)> {
            let (from, to) = (ms("2026-12-23T00:00:00Z"), ms("2026-12-26T00:00:00Z"));
            upcoming_in(&calendar(name), from, to, &TimeZone::UTC)
                .unwrap()
                .into_iter()
                .map(|m| (m.title, m.start_utc_ms))
                .collect()
        };
        assert_eq!(
            titles("moi@exemple.test"),
            [
                ("Point présentiel".to_owned(), ms("2026-12-23T13:00:00Z")),
                ("Visio sans invité".to_owned(), ms("2026-12-23T14:00:00Z")),
                ("Atelier".to_owned(), ms("2026-12-24T15:00:00Z")),
            ]
        );
        // Agenda renommé : propriétaire inconnu, les absences restent écartées.
        let renamed = titles("Travail");
        assert!(renamed.iter().any(|(t, _)| t == "Point présentiel"));
        for hidden in [
            "Absent",
            "Congé posé par un outil",
            "Télétravail",
            "Salle réservée seul",
        ] {
            assert!(renamed.iter().all(|(t, _)| t != hidden), "{hidden}");
        }
    }

    #[test]
    fn annonce_unique_dans_la_fenetre() {
        let m = |uid: &str, start: &str| Meeting {
            uid: uid.into(),
            title: uid.into(),
            start_utc_ms: ms(start),
            end_utc_ms: ms(start),
            location: None,
            attendees: Vec::new(),
            ..Default::default()
        };
        let list = [
            m("bientot", "2026-12-21T09:01:00Z"),
            m("plus-tard", "2026-12-21T09:30:00Z"),
            m("commencee", "2026-12-21T08:50:00Z"),
        ];
        let now = ms("2026-12-21T09:00:00Z");
        let mut seen = BTreeSet::new();
        let due_now: Vec<_> = due(&list, now, LEAD, &seen)
            .iter()
            .map(|m| m.uid.as_str())
            .collect();
        assert_eq!(due_now, ["bientot"]);
        seen.insert(("bientot".to_owned(), list[0].start_utc_ms));
        assert!(due(&list, now, LEAD, &seen).is_empty());
    }

    #[test]
    fn serie_quotidienne_limitee_par_count() {
        let ics = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:q\nSUMMARY:Atelier\nDTSTART:20261221T080000Z\nRRULE:FREQ=DAILY;COUNT=3\nATTENDEE:mailto:a@exemple.invalid\nATTENDEE:mailto:b@exemple.invalid\nEND:VEVENT\nEND:VCALENDAR\n";
        let got = upcoming_in(ics, 0, ms("2027-01-31T00:00:00Z"), &TimeZone::UTC).unwrap();
        assert_eq!(got.len(), 3);
        assert_eq!(got[2].start_utc_ms, ms("2026-12-23T08:00:00Z"));
    }

    #[test]
    fn lien_retrouve_apres_un_nouvel_import() {
        let m = |uid: &str, title: &str, start: &str| Meeting {
            uid: uid.into(),
            title: title.into(),
            start_utc_ms: ms(start),
            end_utc_ms: ms(start) + 1_800_000,
            ..Default::default()
        };
        let link = MeetingLink::of(&m("u1", "Point PDF", "2026-12-21T09:00:00Z"));
        // Même identifiant, même début.
        let agenda = [
            m("u1", "Point PDF", "2026-12-22T09:00:00Z"),
            m("u1", "Point PDF", "2026-12-21T09:00:00Z"),
        ];
        assert_eq!(
            link.resolve(&agenda).unwrap().start_utc_ms,
            ms("2026-12-21T09:00:00Z")
        );
        // Identifiant changé par l'export : même titre, début déplacé d'une heure.
        let agenda = [m("autre", "point pdf ", "2026-12-21T10:00:00Z")];
        assert_eq!(link.resolve(&agenda).unwrap().uid, "autre");
        // Trop loin ou sans rapport : aucun.
        let agenda = [
            m("autre", "Point PDF", "2026-12-22T10:00:00Z"),
            m("x", "Café", "2026-12-21T09:00:00Z"),
        ];
        assert!(link.resolve(&agenda).is_none());
        // Suggestions : même titre d'abord, puis le plus proche.
        let agenda = [
            m("a", "Café", "2026-12-21T09:05:00Z"),
            m("b", "Point PDF", "2026-12-21T11:00:00Z"),
            m("c", "Loin", "2026-12-25T09:00:00Z"),
        ];
        let got: Vec<&str> = suggestions("Point PDF", ms("2026-12-21T09:00:00Z"), &agenda)
            .iter()
            .map(|m| m.uid.as_str())
            .collect();
        assert_eq!(got, ["b", "a"]);
    }
}
