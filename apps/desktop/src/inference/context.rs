//! Seule la sélection validée donne leur identité aux sources. La numérotation
//! du moteur porte sur les fragments réellement visibles dans chaque fenêtre.
use super::TransportError;
use carnet_core::t;
use carnet_core::{SourceRef, synthesis::MAX_QUOTE_CHARS};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub label: String,
    pub reference: SourceRef,
    pub text: String,
}
impl Source {
    pub fn revision(&self) -> u64 {
        match &self.reference {
            SourceRef::Block { revision, .. } | SourceRef::Segment { revision, .. } => {
                revision.get()
            }
        }
    }
    fn note(&self) -> bool {
        matches!(self.reference, SourceRef::Block { .. })
    }
}

#[derive(Clone, Copy)]
pub(super) struct Fragment<'a> {
    pub number: usize,
    pub source: &'a Source,
    pub quote: &'a str,
}

pub(super) struct Window<'a> {
    pub text: String,
    pub fragments: Vec<Fragment<'a>>,
}

impl<'a> Window<'a> {
    fn new() -> Self {
        Self {
            text: String::new(),
            fragments: vec![],
        }
    }

    fn line(&self, piece: Fragment<'_>) -> String {
        let header = match (
            self.fragments.last().map(|f| f.source.note()),
            piece.source.note(),
        ) {
            (None, true) => t!("Notes de la personne :\n", "Personal notes:\n"),
            (None, false) => t!("Transcription :\n", "Transcript:\n"),
            (Some(true), false) => t!("\nTranscription :\n", "\nTranscript:\n"),
            _ => "",
        };
        // Une seule ligne physique par fragment, même en présence d'un faux en-tête.
        format!(
            "{header}[{}] {}\n",
            piece.number,
            piece.quote.replace(['\n', '\r'], " ")
        )
    }

    fn push(&mut self, piece: Fragment<'a>) {
        self.text.push_str(&self.line(piece));
        self.fragments.push(piece);
    }
}

pub(super) fn windows(
    sources: &[Source],
    lines: usize,
    bytes: usize,
) -> Result<Vec<Window<'_>>, TransportError> {
    let mut pieces = Vec::new();
    for note in [true, false] {
        for source in sources.iter().filter(|s| s.note() == note) {
            let mut rest = source.text.as_str();
            while !rest.is_empty() {
                let end = rest
                    .char_indices()
                    .nth(MAX_QUOTE_CHARS)
                    .map_or(rest.len(), |(n, _)| n);
                let (quote, tail) = rest.split_at(end);
                pieces.push(Fragment {
                    number: pieces.len() + 1,
                    source,
                    quote,
                });
                rest = tail;
            }
        }
    }
    if pieces.is_empty() || pieces.len() > 999_999 {
        return Err(TransportError::Context);
    }
    let split = pieces.partition_point(|p| p.source.note());
    // Répéter uniquement les notes courtes. Si elles occupent trop de place, elles
    // suivent le même découpage sans perte que les autres sources.
    let repeat = split < pieces.len()
        && pieces[..split]
            .iter()
            .map(|p| p.quote.len() + 16)
            .sum::<usize>()
            + 32
            <= bytes / 3;
    let (header, content) = pieces.split_at(if repeat { split } else { 0 });
    let start = || {
        let mut w = Window::new();
        for piece in header {
            w.push(*piece);
        }
        w
    };
    let mut result = Vec::new();
    let mut current = start();
    for &piece in content {
        if current.fragments.len() - header.len() >= lines
            || current.text.len() + current.line(piece).len() > bytes
        {
            if current.fragments.len() == header.len() {
                return Err(TransportError::Context);
            }
            result.push(current);
            current = start();
        }
        current.push(piece);
        if current.text.len() > bytes {
            return Err(TransportError::Context);
        }
    }
    result.push(current);
    Ok(result)
}

#[cfg(test)]
pub(super) fn source(label: &str, version: u64, text: &str) -> Source {
    use carnet_core::{BlockId, NoteId, RevisionNumber, SegmentId};
    let revision = RevisionNumber::new(version).unwrap();
    let reference = if label.starts_with('B') {
        SourceRef::Block {
            note: NoteId::new("note").unwrap(),
            block: BlockId::new(label).unwrap(),
            revision,
        }
    } else {
        SourceRef::Segment {
            segment: SegmentId::new(label).unwrap(),
            revision,
        }
    };
    Source {
        label: label.into(),
        reference,
        text: text.into(),
    }
}
