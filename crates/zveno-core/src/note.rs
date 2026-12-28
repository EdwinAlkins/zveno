//! Texte humain, identité des notes et révisions, testés en mémoire avant tout schéma durable.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};

/// Texte saisi par la personne qui prend les notes.
#[derive(Default)]
pub struct Note {
    text: String,
}

impl Note {
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Conserve la saisie telle quelle, y compris les espaces et les retours à la ligne.
    pub fn replace_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
    }
}

identifier!(
    /// Séance de prise de notes. Une note appartient à une seule séance, pour toujours.
    SessionId
);
identifier!(
    /// Identité stable d'une note, indépendante de son titre.
    NoteId
);
identifier!(
    /// Identité stable d'un bloc, conservée d'une révision à l'autre.
    BlockId
);
identifier!(
    /// Identité d'une intention, fournie par l'appelant pour rendre le rejeu sans effet.
    CommandId
);
identifier!(
    /// Personne à l'origine d'une révision.
    AuthorId
);
identifier!(
    /// Projet de rattachement, facultatif.
    ProjectId
);

/// Instant de création et fuseau dans lequel la note a été prise.
///
/// Le cœur ne consulte ni l'horloge ni la base des fuseaux : l'appelant fournit l'instant UTC,
/// le décalage observé et le nom IANA, conservé tel quel pour l'affichage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoteDate {
    utc_ms: i64,
    offset_minutes: i16,
    zone: String,
}

impl NoteDate {
    /// Décalages admis entre −18 h et +18 h.
    pub fn new(
        utc_ms: i64,
        offset_minutes: i16,
        zone: impl Into<String>,
    ) -> Result<Self, NoteError> {
        let zone = zone.into();
        if !(-18 * 60..=18 * 60).contains(&offset_minutes) || zone.trim().is_empty() {
            return Err(NoteError::InvalidDate);
        }
        Ok(Self {
            utc_ms,
            offset_minutes,
            zone,
        })
    }

    pub fn utc_ms(&self) -> i64 {
        self.utc_ms
    }

    pub fn offset_minutes(&self) -> i16 {
        self.offset_minutes
    }

    pub fn zone(&self) -> &str {
        &self.zone
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visibility {
    /// Jamais sélectionnable pour un envoi ou un export partagé.
    Private,
    Shareable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub id: BlockId,
    pub text: String,
    pub visibility: Visibility,
}

/// Contenu modifiable d'une note. Chaque révision en garde une copie complète.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Content {
    pub title: String,
    pub project: Option<ProjectId>,
    pub blocks: Vec<Block>,
}

impl Content {
    /// Texte complet : les blocs dans l'ordre, séparés par une ligne vide.
    pub fn text(&self) -> String {
        let blocks: Vec<&str> = self.blocks.iter().map(|b| b.text.as_str()).collect();
        blocks.join("\n\n")
    }
}

/// Numéro de révision, croissant par note à partir de 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RevisionNumber(u64);

impl RevisionNumber {
    pub const FIRST: Self = Self(1);

    /// Pour relire un numéro affiché ou stocké. Zéro n'existe pas.
    pub fn new(number: u64) -> Option<Self> {
        (number > 0).then_some(Self(number))
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Revision {
    number: RevisionNumber,
    parent: Option<RevisionNumber>,
    author: AuthorId,
    command: CommandId,
    content: Content,
}

impl Revision {
    /// Révision relue depuis un stockage durable.
    pub fn restored(
        number: RevisionNumber,
        author: AuthorId,
        command: CommandId,
        content: Content,
    ) -> Self {
        Self {
            number,
            parent: number.0.checked_sub(1).and_then(RevisionNumber::new),
            author,
            command,
            content,
        }
    }

    pub fn number(&self) -> RevisionNumber {
        self.number
    }

    pub fn parent(&self) -> Option<RevisionNumber> {
        self.parent
    }

    pub fn author(&self) -> &AuthorId {
        &self.author
    }

    pub fn command(&self) -> &CommandId {
        &self.command
    }

    pub fn content(&self) -> &Content {
        &self.content
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Create {
        id: CommandId,
        session: SessionId,
        note: NoteId,
        date: NoteDate,
        author: AuthorId,
        content: Content,
    },
    /// `parent` est la révision affichée au moment de l'édition. Une révision plus récente la rend périmée.
    Edit {
        id: CommandId,
        session: SessionId,
        note: NoteId,
        parent: RevisionNumber,
        author: AuthorId,
        content: Content,
    },
}

impl Command {
    fn id(&self) -> &CommandId {
        match self {
            Command::Create { id, .. } | Command::Edit { id, .. } => id,
        }
    }

    fn session(&self) -> &SessionId {
        match self {
            Command::Create { session, .. } | Command::Edit { session, .. } => session,
        }
    }
}

/// Résultat d'une commande. Un rejeu identique renvoie le même accusé avec `replayed`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    pub note: NoteId,
    pub revision: RevisionNumber,
    pub replayed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoteError {
    EmptyIdentifier,
    InvalidDate,
    DuplicateNote,
    DuplicateBlock(BlockId),
    UnknownNote,
    UnknownRevision,
    /// La révision existe, mais son contenu n'a pas pu être relu.
    HistoryUnavailable,
    WrongSession,
    StaleRevision {
        current: RevisionNumber,
    },
    /// Même identifiant de commande, contenu différent : rien n'est appliqué.
    CommandReused,
    /// La séance a été supprimée : aucune note ne peut y être créée ou modifiée.
    Erased,
}

struct NoteRecord {
    session: SessionId,
    date: NoteDate,
    current: Revision,
    /// Révisions 1 à courante − 1. Vide : à relire dans l'historique durable.
    older: Vec<OnceCell<Box<Revision>>>,
}

/// Relit une ancienne révision déjà écrite. Seules les révisions courantes restent en mémoire.
pub trait History: Send {
    fn revision(&self, note: &NoteId, number: RevisionNumber) -> Option<Revision>;
}

/// Ensemble des notes en mémoire. Toute erreur laisse l'état inchangé.
#[derive(Default)]
pub struct Notebook {
    notes: BTreeMap<NoteId, NoteRecord>,
    /// Le contenu d'une commande est celui de sa révision : ne pas en garder une copie.
    receipts: BTreeMap<CommandId, (NoteId, RevisionNumber)>,
    erased: BTreeSet<SessionId>,
    history: Option<Box<dyn History>>,
}

/// Décision du cœur, calculée sans modifier le carnet.
#[derive(Debug, PartialEq, Eq)]
pub enum Change {
    /// Commande déjà appliquée à l'identique : rien à écrire.
    Replay(Applied),
    /// Révision à écrire durablement avant `Notebook::confirm`.
    New(Pending),
}

/// Révision acceptée par les règles, pas encore publiée.
#[derive(Debug, PartialEq, Eq)]
pub struct Pending {
    command: Command,
    revision: RevisionNumber,
}

impl Pending {
    pub fn command(&self) -> &Command {
        &self.command
    }

    pub fn revision(&self) -> RevisionNumber {
        self.revision
    }

    /// Révision précédente, absente pour une création.
    pub fn parent(&self) -> Option<RevisionNumber> {
        self.revision.0.checked_sub(1).and_then(RevisionNumber::new)
    }
}

impl Notebook {
    /// Carnet adossé à un stockage durable : les anciennes révisions n'y sont lues qu'au besoin.
    /// Chaque révision doit alors être écrite avant `confirm`.
    pub fn with_history(history: Box<dyn History>) -> Self {
        Self {
            history: Some(history),
            ..Self::default()
        }
    }

    /// Reprend une note par sa révision courante. `commands` : une commande par révision, dans
    /// l'ordre, pour qu'un rejeu reste sans effet.
    pub fn restore(
        &mut self,
        session: SessionId,
        note: NoteId,
        date: NoteDate,
        current: Revision,
        commands: Vec<CommandId>,
    ) -> Result<(), NoteError> {
        if self.erased.contains(&session) {
            return Err(NoteError::Erased);
        }
        if self.notes.contains_key(&note) {
            return Err(NoteError::DuplicateNote);
        }
        if commands.len() as u64 != current.number.0 || commands.last() != Some(&current.command) {
            return Err(NoteError::UnknownRevision);
        }
        check_blocks(&current.content)?;
        let mut own = BTreeSet::new();
        if commands
            .iter()
            .any(|id| self.receipts.contains_key(id) || !own.insert(id))
        {
            return Err(NoteError::CommandReused);
        }
        let older = commands[1..].iter().map(|_| OnceCell::new()).collect();
        for (i, id) in commands.into_iter().enumerate() {
            let number = RevisionNumber(i as u64 + 1);
            self.receipts.insert(id, (note.clone(), number));
        }
        self.notes.insert(
            note,
            NoteRecord {
                session,
                date,
                current,
                older,
            },
        );
        Ok(())
    }

    /// Compare une commande rejouée à la révision qu'elle avait produite.
    fn same(
        &self,
        command: &Command,
        applied: &NoteId,
        number: RevisionNumber,
    ) -> Result<bool, NoteError> {
        let record = self.record(applied)?;
        let (session, note, author, content) = match command {
            Command::Create {
                session,
                note,
                date,
                author,
                content,
                ..
            } => {
                if number != RevisionNumber::FIRST || &record.date != date {
                    return Ok(false);
                }
                (session, note, author, content)
            }
            Command::Edit {
                session,
                note,
                parent,
                author,
                content,
                ..
            } => {
                if parent.0 + 1 != number.0 {
                    return Ok(false);
                }
                (session, note, author, content)
            }
        };
        if note != applied || session != &record.session {
            return Ok(false);
        }
        let revision = self.revision(applied, number)?;
        Ok(&revision.author == author && &revision.content == content)
    }

    /// Applique en mémoire seulement. Le bureau passe par `prepare`, l'écriture, puis `confirm`.
    pub fn apply(&mut self, command: Command) -> Result<Applied, NoteError> {
        match self.prepare(command)? {
            Change::Replay(applied) => Ok(applied),
            Change::New(pending) => self.confirm(pending),
        }
    }

    pub fn prepare(&self, command: Command) -> Result<Change, NoteError> {
        // Avant les accusés : un rejeu tardif ne recrée jamais une séance supprimée.
        if self.erased.contains(command.session()) {
            return Err(NoteError::Erased);
        }
        if let Some((note, number)) = self.receipts.get(command.id()) {
            if !self.same(&command, note, *number)? {
                return Err(NoteError::CommandReused);
            }
            return Ok(Change::Replay(Applied {
                note: note.clone(),
                revision: *number,
                replayed: true,
            }));
        }

        let revision = match &command {
            Command::Create { note, content, .. } => {
                if self.notes.contains_key(note) {
                    return Err(NoteError::DuplicateNote);
                }
                check_blocks(content)?;
                RevisionNumber::FIRST
            }
            Command::Edit {
                session,
                note,
                parent,
                content,
                ..
            } => {
                let record = self.record(note)?;
                if &record.session != session {
                    return Err(NoteError::WrongSession);
                }
                let current = record.current.number;
                if *parent != current {
                    return Err(NoteError::StaleRevision { current });
                }
                check_blocks(content)?;
                RevisionNumber(current.0 + 1)
            }
        };
        Ok(Change::New(Pending { command, revision }))
    }

    /// Publie une révision écrite. Les règles sont revérifiées : une décision devenue périmée est refusée.
    pub fn confirm(&mut self, pending: Pending) -> Result<Applied, NoteError> {
        let Pending { command, revision } = pending;
        match self.prepare(command.clone())? {
            Change::New(again) if again.revision == revision => {}
            Change::New(again) => {
                return Err(NoteError::StaleRevision {
                    current: RevisionNumber(again.revision.0 - 1),
                });
            }
            Change::Replay(applied) => return Ok(applied),
        }

        let make = |id, author, content| Revision::restored(revision, author, id, content);
        let (id, note) = match command {
            Command::Create {
                id,
                session,
                note,
                date,
                author,
                content,
            } => {
                self.notes.insert(
                    note.clone(),
                    NoteRecord {
                        session,
                        date,
                        current: make(id.clone(), author, content),
                        older: Vec::new(),
                    },
                );
                (id, note)
            }
            Command::Edit {
                id,
                note,
                author,
                content,
                ..
            } => {
                let record = self
                    .notes
                    .get_mut(&note)
                    .expect("note vérifiée par prepare");
                let next = make(id.clone(), author, content);
                let previous = std::mem::replace(&mut record.current, next);
                let kept = if self.history.is_some() {
                    // Déjà écrites : ne garder aucune ancienne version, même relue.
                    record.older.iter_mut().for_each(|r| drop(r.take()));
                    OnceCell::new()
                } else {
                    OnceCell::from(Box::new(previous))
                };
                record.older.push(kept);
                (id, note)
            }
        };
        self.receipts.insert(id, (note.clone(), revision));
        Ok(Applied {
            note,
            revision,
            replayed: false,
        })
    }

    pub fn current(&self, note: &NoteId) -> Result<&Revision, NoteError> {
        Ok(&self.record(note)?.current)
    }

    /// Présente une révision antérieure sans la rendre courante.
    pub fn revision(&self, note: &NoteId, number: RevisionNumber) -> Result<&Revision, NoteError> {
        let record = self.record(note)?;
        if number == record.current.number {
            return Ok(&record.current);
        }
        let cell = record
            .older
            .get(number.0 as usize - 1)
            .ok_or(NoteError::UnknownRevision)?;
        if let Some(known) = cell.get() {
            return Ok(known);
        }
        let read = self
            .history
            .as_ref()
            .and_then(|h| h.revision(note, number))
            .filter(|r| r.number == number)
            .ok_or(NoteError::HistoryUnavailable)?;
        Ok(cell.get_or_init(|| Box::new(read)))
    }

    pub fn session(&self, note: &NoteId) -> Result<&SessionId, NoteError> {
        Ok(&self.record(note)?.session)
    }

    pub fn date(&self, note: &NoteId) -> Result<&NoteDate, NoteError> {
        Ok(&self.record(note)?.date)
    }

    /// Oublie les notes, révisions et accusés d'une séance, puis refuse toute commande qui la vise.
    /// Renvoie les notes retirées. Sans effet sur une séance déjà supprimée.
    pub fn erase_session(&mut self, session: &SessionId) -> Vec<NoteId> {
        let removed: Vec<NoteId> = self.notes_in(session).cloned().collect();
        for note in &removed {
            self.notes.remove(note);
        }
        self.receipts.retain(|_, (note, _)| !removed.contains(note));
        self.erased.insert(session.clone());
        removed
    }

    pub fn is_erased(&self, session: &SessionId) -> bool {
        self.erased.contains(session)
    }

    /// Toutes les notes et leur révision courante, dans l'ordre des identifiants.
    pub fn notes(&self) -> impl Iterator<Item = (&NoteId, &Revision)> {
        self.notes.iter().map(|(id, record)| (id, &record.current))
    }

    /// Notes d'une séance, dans l'ordre des identifiants.
    pub fn notes_in(&self, session: &SessionId) -> impl Iterator<Item = &NoteId> {
        self.notes
            .iter()
            .filter(move |(_, record)| &record.session == session)
            .map(|(id, _)| id)
    }

    fn record(&self, note: &NoteId) -> Result<&NoteRecord, NoteError> {
        self.notes.get(note).ok_or(NoteError::UnknownNote)
    }
}

fn check_blocks(content: &Content) -> Result<(), NoteError> {
    let mut seen = BTreeSet::new();
    for block in &content.blocks {
        if !seen.insert(&block.id) {
            return Err(NoteError::DuplicateBlock(block.id.clone()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Stockage fictif : sait rendre la révision 1, compte ses lectures.
    struct Archive(Arc<Mutex<(u32, Option<Revision>)>>);

    impl History for Archive {
        fn revision(&self, _: &NoteId, _: RevisionNumber) -> Option<Revision> {
            let mut state = self.0.lock().unwrap();
            state.0 += 1;
            state.1.clone()
        }
    }

    #[test]
    fn historique_relu_au_besoin_sans_perdre_l_idempotence() {
        let (session, note) = (SessionId::new("s").unwrap(), NoteId::new("n").unwrap());
        let date = NoteDate::new(0, 0, "UTC").unwrap();
        let author = AuthorId::new("moi").unwrap();
        let id = |n: u64| CommandId::new(format!("c{n}")).unwrap();
        let content = |text: &str| Content {
            title: text.into(),
            project: None,
            blocks: vec![],
        };
        let create = |text: &str| Command::Create {
            id: id(1),
            session: session.clone(),
            note: note.clone(),
            date: date.clone(),
            author: author.clone(),
            content: content(text),
        };
        let edit = |parent: u64, text: &str| Command::Edit {
            id: id(parent + 1),
            session: session.clone(),
            note: note.clone(),
            parent: RevisionNumber(parent),
            author: author.clone(),
            content: content(text),
        };
        let revision = |n: u64, text: &str| {
            Revision::restored(RevisionNumber(n), author.clone(), id(n), content(text))
        };
        let state = Arc::new(Mutex::new((0, Some(revision(1, "un")))));
        let mut book = Notebook::with_history(Box::new(Archive(state.clone())));
        let restore = |book: &mut Notebook, commands| {
            book.restore(
                session.clone(),
                note.clone(),
                date.clone(),
                revision(2, "deux"),
                commands,
            )
        };
        // Une séquence incomplète est refusée sans rien laisser.
        assert!(restore(&mut book, vec![id(2)]).is_err());
        assert!(restore(&mut book, vec![id(2), id(2)]).is_err());
        assert_eq!(book.notes().count(), 0);
        restore(&mut book, vec![id(1), id(2)]).unwrap();

        // La révision courante ne demande aucune lecture.
        assert!(book.apply(edit(1, "deux")).unwrap().replayed);
        assert_eq!(book.apply(edit(1, "autre")), Err(NoteError::CommandReused));
        assert_eq!(state.lock().unwrap().0, 0);
        // L'ancienne est lue une fois, puis comparée à l'identique.
        assert!(book.apply(create("un")).unwrap().replayed);
        assert_eq!(book.apply(create("autre")), Err(NoteError::CommandReused));
        assert_eq!(state.lock().unwrap().0, 1);
        // Après une écriture, plus aucune ancienne version en mémoire.
        assert!(!book.apply(edit(2, "trois")).unwrap().replayed);
        assert_eq!(
            book.revision(&note, RevisionNumber(1))
                .unwrap()
                .content()
                .title,
            "un"
        );
        assert_eq!(state.lock().unwrap().0, 2);
        // Illisible, ou autre révision que celle demandée : erreur, jamais une réponse fausse.
        assert_eq!(
            book.revision(&note, RevisionNumber(2)),
            Err(NoteError::HistoryUnavailable)
        );
        state.lock().unwrap().1 = None;
        assert_eq!(
            book.apply(edit(1, "deux")),
            Err(NoteError::HistoryUnavailable)
        );
        assert_eq!(
            book.revision(&note, RevisionNumber(9)),
            Err(NoteError::UnknownRevision)
        );
    }
}
