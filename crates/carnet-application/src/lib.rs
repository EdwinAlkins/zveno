//! Commandes de rédaction. Le coordinateur exécute prepare et insert sur l'écrivain,
//! et la seule extraction sur un travailleur sans accès au carnet.
use carnet_core::tf;
use carnet_core::{
    Change, NoteId, Notebook, Pending, RevisionNumber, Segment, SessionId, Stability, report,
};
pub mod notes;

/// L01 · Point relevé pour reprendre le fil, avec les passages cités (index dans la liste
/// fournie, à partir de 0).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatchUpPoint {
    pub kind: String,
    pub text: String,
    pub passages: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatchUp {
    pub summary: String,
    pub points: Vec<CatchUpPoint>,
}

pub trait Provider {
    type Error;
    /// `notes` : repères de la personne, à ne jamais présenter comme des propos tenus.
    fn extract(&self, notes: &[String], passages: &[String]) -> Result<CatchUp, Self::Error>;
}

pub struct Draft {
    pub summary: String,
    pub points: Vec<report::Claim>,
}

/// Borne UTF-8 conservatrice pour 8192 tokens, dont 1024 de sortie,
/// la consigne et le gabarit. Le moteur vérifie encore le nombre exact.
pub const CONTEXT_BYTES: usize = 5500;
/// Part du contexte réservée aux notes et à leur consigne, prise sur les passages.
const NOTES_BYTES: usize = 1000;
const NOTES_HEADER: usize = 350;
/// Passages montrés pour une note.
const NOTE_PROOFS: usize = 3;
const LINES: usize = 80;
const HEADER: usize = 64;
const NUMBER: usize = 8;

struct Batch {
    passages: Vec<String>,
    originals: Vec<usize>,
}

fn batches<'a>(passages: impl Iterator<Item = &'a str>, limit: usize) -> Vec<Batch> {
    let mut result = Vec::new();
    let mut current = Batch {
        passages: vec![],
        originals: vec![],
    };
    let mut used = HEADER;
    for (i, text) in passages.enumerate() {
        let mut rest = text;
        while !rest.is_empty() {
            let end = rest.floor_char_boundary(limit - HEADER - NUMBER);
            if current.passages.len() == LINES || used + NUMBER + end > limit {
                result.push(current);
                current = Batch {
                    passages: vec![],
                    originals: vec![],
                };
                used = HEADER;
            }
            current.passages.push(rest[..end].to_owned());
            current.originals.push(i);
            used += end + NUMBER;
            rest = &rest[end..];
        }
    }
    if !current.passages.is_empty() {
        result.push(current);
    }
    result
}

#[derive(Debug)]
pub enum DraftError<E> {
    Provider(E),
    InvalidPoint,
}

pub fn draft<P: Provider + ?Sized>(
    provider: &P,
    notes: &[String],
    sources: &[Segment],
    progress: &dyn Fn(usize, usize),
) -> Result<Draft, DraftError<P::Error>> {
    use report::{Citation, Claim, Nature};
    let texts: Vec<&str> = sources.iter().map(|s| s.text.as_str()).collect();
    let related = notes::related(notes, &texts);
    let limit = if related.iter().all(Vec::is_empty) {
        CONTEXT_BYTES
    } else {
        CONTEXT_BYTES - NOTES_BYTES - NOTES_HEADER
    };
    let windows = batches(texts.iter().copied(), limit);

    let total = windows.len() + usize::from(windows.len() > 1);
    progress(0, total);
    let mut summaries = Vec::new();
    let mut points = Vec::new();
    for (i, window) in windows.iter().enumerate() {
        let part = provider
            .extract(
                &guides(notes, &related, &window.originals),
                &window.passages,
            )
            .map_err(DraftError::Provider)?;
        if !part.summary.trim().is_empty() {
            summaries.push(part.summary.trim().to_owned());
        }
        for point in part.points {
            let nature = match point.kind.as_str() {
                "decision" => Nature::Decision,
                "action" => Nature::Action,
                "question_ouverte" => Nature::Question,
                "point" => Nature::Point,
                _ => return Err(DraftError::InvalidPoint),
            };
            let mut cited = Vec::new();
            for index in point.passages {
                let original = *window
                    .originals
                    .get(index)
                    .ok_or(DraftError::InvalidPoint)?;
                let segment = &sources[original];
                if segment.stability != Stability::Final {
                    return Err(DraftError::InvalidPoint);
                }
                cited.push((
                    Citation {
                        segment: segment.id.clone(),
                        revision: segment.revision,
                        start_ms: segment.start_ms,
                    },
                    window.passages[index].as_str(),
                ));
            }
            points.push(
                Claim::from_sources(nature, &point.text, cited).ok_or(DraftError::InvalidPoint)?,
            );
        }
        progress(i + 1, total);
    }
    // Une condensation hors budget ne doit pas faire disparaître les premiers résumés.
    let summary = if summaries.len() > 1
        && batches(summaries.iter().map(String::as_str), CONTEXT_BYTES).len() == 1
    {
        let condensed = provider
            .extract(&[], &summaries)
            .map_err(DraftError::Provider)?
            .summary;
        if condensed.trim().is_empty() {
            summaries.join("\n\n")
        } else {
            condensed
        }
    } else {
        summaries.join("\n\n")
    };
    if windows.len() > 1 {
        progress(total, total);
    }
    report::compare_sources(&mut points, sources);
    for (note, found) in notes.iter().zip(&related) {
        let cited = found
            .iter()
            .take(NOTE_PROOFS)
            .map(|&i| {
                let s = &sources[i];
                let citation = Citation {
                    segment: s.id.clone(),
                    revision: s.revision,
                    start_ms: s.start_ms,
                };
                (citation, s.text.as_str())
            })
            .collect();
        points.extend(Claim::from_sources(
            Nature::Note,
            &tf!("« {note} »", "“{note}”"),
            cited,
        ));
    }
    Ok(Draft { summary, points })
}

/// Notes utiles à une tranche : celles dont elle parle. Une note sans rapport pousserait le
/// moteur à inventer un lien.
fn guides(notes: &[String], related: &[Vec<usize>], originals: &[usize]) -> Vec<String> {
    let mut left = NOTES_BYTES;
    notes
        .iter()
        .zip(related)
        .filter(|(_, found)| found.iter().any(|i| originals.contains(i)))
        .map(|(note, _)| note)
        .take_while(|note| {
            let fits = note.len() + 3 <= left;
            left = left.saturating_sub(note.len() + 3);
            fits
        })
        .cloned()
        .collect()
}

pub struct Prepare<'a> {
    pub session: &'a SessionId,
    pub note: &'a NoteId,
}

pub struct Job {
    pub generation: String,
    pub sources: Vec<Segment>,
}

pub struct Insert<'a> {
    pub note: &'a NoteId,
    pub generation: &'a str,
    pub expected: RevisionNumber,
    pub append: bool,
}

pub struct Ready {
    pub generation: String,
    pub base: RevisionNumber,
    pub text: String,
    pub compare: bool,
}

#[derive(Debug)]
pub struct InsertedReport {
    pub parent: RevisionNumber,
    pub revision: RevisionNumber,
    pub text: String,
}

/// Réserver les sources et consommer le résultat sont deux transactions distinctes.
/// Le dépôt vérifie l'identité de la génération et des sources au commit.
pub trait Repository {
    type Error;
    fn reserve(
        &mut self,
        command: &Prepare<'_>,
        base: RevisionNumber,
        sources: &[Segment],
    ) -> Result<String, Self::Error>;
    fn commit(&mut self, pending: &Pending, generation: &str) -> Result<(), Self::Error>;
}

#[derive(Debug)]
pub enum Error<E> {
    Stale,
    Empty,
    Storage(E),
}

pub fn prepare<R: Repository>(
    repo: &mut R,
    book: &Notebook,
    command: Prepare<'_>,
    mut sources: Vec<Segment>,
) -> Result<Job, Error<R::Error>> {
    if book.session(command.note).ok() != Some(command.session) {
        return Err(Error::Stale);
    }
    let base = book
        .current(command.note)
        .map_err(|_| Error::Stale)?
        .number();
    sources.retain(|s| s.stability == Stability::Final && !s.text.trim().is_empty());
    if sources.is_empty() {
        return Err(Error::Empty);
    }
    let generation = repo
        .reserve(&command, base, &sources)
        .map_err(Error::Storage)?;
    Ok(Job {
        generation,
        sources,
    })
}

pub fn insert<R: Repository>(
    repo: &mut R,
    book: &mut Notebook,
    command: Insert<'_>,
    ready: Ready,
) -> Result<InsertedReport, Error<R::Error>> {
    let Insert {
        note,
        generation,
        expected,
        append,
    } = command;
    let current = book.current(note).map_err(|_| Error::Stale)?;
    if ready.generation != generation
        || current.number() != expected
        || (!append && (ready.compare || ready.base != expected))
    {
        return Err(Error::Stale);
    }
    let session = book.session(note).map_err(|_| Error::Stale)?.clone();
    let edit = report::edit(
        session,
        note.clone(),
        current,
        generation,
        ready.text,
        append,
    )
    .ok_or(Error::Stale)?;
    let Change::New(pending) = book.prepare(edit).map_err(|_| Error::Stale)? else {
        return Err(Error::Stale);
    };
    repo.commit(&pending, generation).map_err(Error::Storage)?;
    let applied = book.confirm(pending).map_err(|_| Error::Stale)?;
    let text = book
        .current(note)
        .map_err(|_| Error::Stale)?
        .content()
        .blocks
        .iter()
        .map(|b| b.text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    Ok(InsertedReport {
        parent: expected,
        revision: applied.revision,
        text,
    })
}
