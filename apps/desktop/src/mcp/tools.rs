//! Outils proposés à l'agent. Chaque réponse est bornée et dit comment lire la suite. Les
//! descriptions, destinées au modèle, restent en anglais.
use carnet_core::{Track, t, tf};
use jiff::{Timestamp, civil::Date, tz::Offset, tz::TimeZone};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::storage::{Filter, HitKind, Meeting, Reader, StoreError};

pub const NAMES: [&str; 4] = ["list_meetings", "search", "read_note", "read_transcript"];

const MAX_RESULTS: usize = 50;
/// Caractères par réponse, sous les limites habituelles des agents.
const NOTE_CHARS: usize = 30_000;
const TRANSCRIPT_CHARS: usize = 20_000;
const MAX_QUERY: usize = 500;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct List {
    from: Option<String>,
    to: Option<String>,
    project: Option<String>,
    limit: Option<usize>,
    skip: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    query: String,
    from: Option<String>,
    to: Option<String>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Note {
    id: String,
    #[serde(default)]
    skip: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Transcript {
    id: String,
    from: Option<String>,
    to: Option<String>,
    #[serde(default)]
    skip: usize,
}

pub fn list() -> Value {
    let day = |what: &str| json!({"type": "string", "description": format!("{what} day, included, YYYY-MM-DD")});
    let limit = json!({"type": "integer", "minimum": 1, "maximum": MAX_RESULTS, "description": "Maximum results, 20 by default"});
    let skip = |what: &str| json!({"type": "integer", "minimum": 0, "description": format!("{what} to skip, given by the previous answer to read on")});
    let id = json!({"type": "string", "description": "Meeting id from list_meetings or search"});
    let tool = |name: &str, title: &str, description: &str, properties: Value, required: Value| {
        json!({
            "name": name,
            "title": title,
            "description": description,
            "inputSchema": {
                "type": "object",
                "properties": properties,
                "required": required,
                "additionalProperties": false,
            },
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false,
            },
        })
    };
    json!([
        tool(
            NAMES[0],
            t!("Lister les réunions", "List meetings"),
            "List the user's meetings and notes, most recent first, with date, title and id. Use it for questions such as \"my last meeting\".",
            json!({"from": day("First"), "to": day("Last"), "project": {"type": "string", "description": "Exact project name"}, "limit": limit, "skip": skip("Meetings")}),
            json!([]),
        ),
        tool(
            NAMES[1],
            t!("Chercher dans les réunions", "Search meetings"),
            "Search all notes, summaries and transcripts by keywords. Returns short excerpts with the meeting id and, for a transcript passage, its time.",
            json!({"query": {"type": "string", "description": "A few keywords, in the language of the meeting"}, "from": day("First"), "to": day("Last"), "limit": limit}),
            json!(["query"]),
        ),
        tool(
            NAMES[2],
            t!("Lire une note", "Read a note"),
            "Read a meeting note: what the user wrote and the meeting summary. Read this before the transcript.",
            json!({"id": id, "skip": skip("Characters")}),
            json!(["id"]),
        ),
        tool(
            NAMES[3],
            t!("Lire le verbatim", "Read the transcript"),
            "Read the transcript of a meeting, with times and who spoke (the user, or the other participants together). Use it when the note lacks a detail, and prefer a time range.",
            json!({
                "id": id,
                "from": {"type": "string", "description": "Start time in the meeting, HH:MM:SS"},
                "to": {"type": "string", "description": "End time in the meeting, HH:MM:SS"},
                "skip": skip("Passages"),
            }),
            json!(["id"]),
        ),
    ])
}

/// Résultat pour l'agent, ou explication d'un refus.
pub fn call(reader: &Reader, name: &str, arguments: Value) -> Result<String, String> {
    match name {
        "list_meetings" => meetings(reader, parse(arguments)?),
        "search" => search(reader, parse(arguments)?),
        "read_note" => note(reader, parse(arguments)?),
        _ => transcript(reader, parse(arguments)?),
    }
}

fn parse<T: DeserializeOwned>(arguments: Value) -> Result<T, String> {
    serde_json::from_value(arguments)
        .map_err(|e| tf!("Paramètres incorrects : {e}", "Invalid arguments: {e}"))
}

fn storage(err: StoreError) -> String {
    super::unreadable(&err)
}

fn meetings(reader: &Reader, args: List) -> Result<String, String> {
    let limit = limit(args.limit);
    let filter = Filter {
        project: args.project,
        ..days(args.from.as_deref(), args.to.as_deref())?
    };
    // Une de plus : savoir s'il en reste.
    let mut found = reader
        .meetings(&filter, limit + 1, args.skip)
        .map_err(storage)?;
    if found.is_empty() {
        return Ok(t!("Aucune réunion.", "No meetings.").into());
    }
    let more = found.len() > limit;
    found.truncate(limit);
    let mut out: String = found
        .iter()
        .map(|m| format!("- {}\n", heading(m)))
        .collect();
    if more {
        out.push_str(&next(args.skip + limit));
    }
    Ok(out)
}

fn search(reader: &Reader, args: Search) -> Result<String, String> {
    let query: String = args.query.chars().take(MAX_QUERY).collect();
    let filter = days(args.from.as_deref(), args.to.as_deref())?;
    let found = reader
        .search(&query, &filter, limit(args.limit))
        .map_err(storage)?;
    if found.is_empty() {
        return Ok(t!("Aucun résultat.", "No results.").into());
    }
    Ok(found
        .iter()
        .map(|f| {
            let place = match (f.hit.kind, f.start_ms) {
                (HitKind::Segment, Some(ms)) => {
                    let who = speaker(f.hit.track.as_deref() == Some("micro"));
                    format!("{} {} · {who}", t!("Verbatim", "Transcript"), clock(ms))
                }
                _ => t!("Note", "Note").to_owned(),
            };
            // Un passage est court : le donner entier évite un second appel.
            let text = f.hit.segment_text.as_ref().unwrap_or(&f.hit.snippet);
            format!(
                "- {}\n  {place} : {}\n",
                heading(&f.meeting),
                one_line(text)
            )
        })
        .collect())
}

fn note(reader: &Reader, args: Note) -> Result<String, String> {
    let meeting = find(reader, &args.id)?;
    let text = reader.content(&meeting).map_err(storage)?.text();
    let total = text.chars().count();
    let part: String = text.chars().skip(args.skip).take(NOTE_CHARS).collect();
    let mut out = format!("{}\n\n{part}\n", heading(&meeting));
    if total > args.skip.saturating_add(NOTE_CHARS) {
        out.push_str(&next(args.skip + NOTE_CHARS));
    }
    Ok(out)
}

fn transcript(reader: &Reader, args: Transcript) -> Result<String, String> {
    let meeting = find(reader, &args.id)?;
    let from = args.from.as_deref().map(time).transpose()?.unwrap_or(0);
    // Une heure à la seconde couvre toute cette seconde.
    let to = match args.to.as_deref().map(time).transpose()? {
        Some(ms) => ms + 999,
        None => u64::MAX,
    };
    let passages = reader.transcript(&meeting).map_err(storage)?;
    let mut out = format!("{}\n\n", heading(&meeting));
    if passages.is_empty() {
        out.push_str(t!(
            "Pas de verbatim pour cette note.",
            "This note has no transcript."
        ));
        return Ok(out);
    }
    let mut chosen = passages
        .iter()
        .filter(|p| p.end_ms.unwrap_or(p.segment.start_ms) >= from && p.segment.start_ms <= to)
        .skip(args.skip)
        .peekable();
    if chosen.peek().is_none() {
        let last = passages.last().map_or(0, |p| p.segment.start_ms);
        out.push_str(&tf!(
            "Aucun passage ici. Le verbatim va jusqu'à {}.",
            "No passages here. The transcript runs until {}.",
            clock(last)
        ));
        return Ok(out);
    }
    let mut size = 0;
    for (shown, p) in chosen.enumerate() {
        let line = format!(
            "[{}] {} : {}\n",
            clock(p.segment.start_ms),
            speaker(p.segment.track == Track::Microphone),
            one_line(&p.segment.text)
        );
        size += line.chars().count();
        if shown > 0 && size > TRANSCRIPT_CHARS {
            out.push_str(&next(args.skip + shown));
            break;
        }
        out.push_str(&line);
    }
    Ok(out)
}

fn find(reader: &Reader, id: &str) -> Result<Meeting, String> {
    reader.meeting(id).map_err(storage)?.ok_or_else(|| {
        t!(
            "Réunion introuvable. Prenez l'identifiant donné par list_meetings ou search.",
            "Meeting not found. Use the id given by list_meetings or search."
        )
        .into()
    })
}

fn limit(asked: Option<usize>) -> usize {
    asked.unwrap_or(20).clamp(1, MAX_RESULTS)
}

fn next(skip: usize) -> String {
    tf!(
        "\n(Suite : même demande avec skip={skip})\n",
        "\n(More: same request with skip={skip})\n"
    )
}

fn heading(m: &Meeting) -> String {
    let date = Offset::from_seconds(m.offset_minutes * 60)
        .ok()
        .zip(Timestamp::from_millisecond(m.utc_ms).ok())
        .map(|(offset, at)| {
            offset
                .to_datetime(at)
                .strftime("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default();
    let project = match &m.project {
        Some(p) => format!(" · {}", tf!("projet {}", "project {}", one_line(p))),
        None => String::new(),
    };
    let transcript = match m.passages {
        0 => t!("sans verbatim", "no transcript"),
        _ => t!("avec verbatim", "has transcript"),
    };
    format!(
        "{date} · {}{project} · {transcript} · id={}",
        one_line(&m.title),
        m.note
    )
}

/// Un texte enregistré ne doit pas pouvoir imiter une ligne de résultat.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn speaker(me: bool) -> &'static str {
    if me { t!("Moi", "Me") } else { "Participants" }
}

fn clock(ms: u64) -> String {
    let s = ms / 1000;
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// « 01:02:03 », « 02:03 » ou « 123 » secondes, en millisecondes.
fn time(text: &str) -> Result<u64, String> {
    let mut seconds = Some(0_u64);
    for part in text.trim().split(':') {
        seconds = seconds
            .zip(part.parse::<u32>().ok())
            .and_then(|(s, n)| s.checked_mul(60)?.checked_add(n.into()));
    }
    seconds
        .filter(|s| *s < 1_000_000 && text.matches(':').count() < 3)
        .map(|s| s * 1000)
        .ok_or_else(|| {
            tf!(
                "Heure incorrecte : {text}. Format attendu : HH:MM:SS.",
                "Invalid time: {text}. Expected HH:MM:SS."
            )
        })
}

/// Jours entiers, dans le fuseau du poste.
fn days(from: Option<&str>, to: Option<&str>) -> Result<Filter, String> {
    let start = |text: &str, next: bool| {
        let day: Option<Date> = text.trim().parse().ok();
        day.and_then(|d| if next { d.tomorrow().ok() } else { Some(d) })
            .and_then(|d| d.to_zoned(TimeZone::system()).ok())
            .map(|z| z.timestamp().as_millisecond())
            .ok_or_else(|| {
                tf!(
                    "Date incorrecte : {text}. Format attendu : AAAA-MM-JJ.",
                    "Invalid date: {text}. Expected YYYY-MM-DD."
                )
            })
    };
    Ok(Filter {
        project: None,
        from_utc_ms: from.map(|d| start(d, false)).transpose()?,
        to_utc_ms: to.map(|d| start(d, true)).transpose()?.map(|ms| ms - 1),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heures_et_dates_saisies_par_un_agent() {
        assert_eq!(time("01:02:03"), Ok(3_723_000));
        assert_eq!(time("02:03"), Ok(123_000));
        assert_eq!(time("90"), Ok(90_000));
        for wrong in ["", "a", "1:-2", "1:2:3:4", "99999999999", "4000000000:0:0"] {
            assert!(time(wrong).is_err(), "{wrong}");
        }
        assert_eq!(clock(3_723_999), "01:02:03");
        let day = days(Some("2026-12-21"), Some("2026-12-21")).unwrap();
        let length = day.to_utc_ms.unwrap() - day.from_utc_ms.unwrap();
        assert_eq!(length, 86_400_000 - 1);
        assert!(days(Some("21/12/2026"), None).is_err());
    }
}
