//! Commandes de rédaction. Le coordinateur exécute prepare et insert sur l'écrivain,
//! et la seule extraction sur un travailleur sans accès au carnet.
use zveno_core::{
    Change, NoteId, Notebook, Pending, RevisionNumber, Segment, SessionId, Stability, report,
};
use zveno_i18n::tr;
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
    /// Réponse inexploitable, par exemple coupée à la limite de sortie du moteur : une tranche
    /// plus courte peut réussir. Le même envoi redonnerait la même réponse.
    fn retry_shorter(_error: &Self::Error) -> bool {
        false
    }
}

pub struct Draft {
    pub summary: String,
    pub points: Vec<report::Claim>,
    /// Extraits que le moteur n'a pas su traiter : début du premier et du dernier passage.
    pub missing: Vec<(u64, u64)>,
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

/// Une tranche refusée est coupée en deux, puis en quatre. Au-delà, elle est signalée.
const MAX_SPLITS: u32 = 2;

struct Batch {
    passages: Vec<String>,
    originals: Vec<usize>,
}

impl Batch {
    fn split(mut self) -> (Self, Self) {
        let half = self.passages.len() / 2;
        let end = Self {
            passages: self.passages.split_off(half),
            originals: self.originals.split_off(half),
        };
        (self, end)
    }
}

/// Lit une tranche, en la coupant si la réponse est inexploitable. Rend les extraits lus dans
/// l'ordre de la réunion, et la dernière erreur si au moins un extrait a été abandonné.
#[allow(clippy::type_complexity)]
fn read<P: Provider + ?Sized>(
    provider: &P,
    window: Batch,
    guides: &dyn Fn(&[usize]) -> Vec<String>,
) -> Result<(Vec<(Batch, Option<CatchUp>)>, Option<P::Error>), P::Error> {
    let mut parts = Vec::new();
    let mut refused = None;
    let mut left = vec![(window, 0)];
    while let Some((batch, splits)) = left.pop() {
        match provider.extract(&guides(&batch.originals), &batch.passages) {
            Ok(part) => parts.push((batch, Some(part))),
            Err(e) if !P::retry_shorter(&e) => return Err(e),
            Err(_) if splits < MAX_SPLITS && batch.passages.len() > 1 => {
                let (start, end) = batch.split();
                left.push((end, splits + 1));
                left.push((start, splits + 1));
            }
            Err(e) => {
                refused = Some(e);
                parts.push((batch, None));
            }
        }
    }
    Ok((parts, refused))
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

    let several = windows.len() > 1;
    let total = windows.len() + usize::from(several);
    progress(0, total);
    let mut summaries = Vec::new();
    let mut points = Vec::new();
    let mut missing = Vec::new();
    let mut parts = Vec::new();
    for (i, window) in windows.into_iter().enumerate() {
        let (read, refused) = read(provider, window, &|originals| {
            guides(notes, &related, originals)
        })
        .map_err(DraftError::Provider)?;
        parts.extend(read);
        // Rien d'exploitable depuis le début : inutile d'insister sur toute la réunion.
        if let Some(e) = refused
            && parts.iter().all(|(_, part)| part.is_none())
        {
            return Err(DraftError::Provider(e));
        }
        progress(i + 1, total);
    }
    for (window, part) in parts {
        let Some(part) = part else {
            let at = |i: Option<&usize>| i.map_or(0, |&i| sources[i].start_ms);
            missing.push((at(window.originals.first()), at(window.originals.last())));
            continue;
        };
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
    }
    // Une condensation hors budget ne doit pas faire disparaître les premiers résumés.
    let summary = if summaries.len() > 1
        && batches(summaries.iter().map(String::as_str), CONTEXT_BYTES).len() == 1
    {
        let condensed = match provider.extract(&[], &summaries) {
            Ok(part) => part.summary,
            Err(e) if P::retry_shorter(&e) => String::new(),
            Err(e) => return Err(DraftError::Provider(e)),
        };
        if condensed.trim().is_empty() {
            summaries.join("\n\n")
        } else {
            condensed
        }
    } else {
        summaries.join("\n\n")
    };
    if several {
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
            &tr!("report-quoted-note", note = note.as_str()),
            cited,
        ));
    }
    Ok(Draft {
        summary,
        points,
        missing,
    })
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
        .text();
    Ok(InsertedReport {
        parent: expected,
        revision: applied.revision,
        text,
    })
}
