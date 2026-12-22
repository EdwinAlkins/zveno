//! Les décisions de relecture forment une chaîne séparée des révisions humaines.
//! Une purge détruit aussi les reformulations. Aucun texte n'est copié dans la chaîne.
use super::{Store, StoreError, derived::revision_number, erasure};
use carnet_core::templates::{Plan, Template};
use carnet_core::{
    Decision, Inspection, NoteId, Notebook, Proposal, ProposalId, Resolver, Review, RevisionNumber,
};
use rusqlite::params;

#[derive(Clone, Debug)]
pub struct ReviewChoice {
    pub template: Template,
    pub note: NoteId,
    pub base: RevisionNumber,
    pub parent: Option<RevisionNumber>,
    pub proposal: ProposalId,
    pub decision: Decision,
    pub replacement: Option<String>,
}

#[derive(Debug)]
pub struct Reading {
    pub template: Option<String>,
    pub number: RevisionNumber,
    pub parent: Option<RevisionNumber>,
    pub base: RevisionNumber,
    /// Absent si la proposition ou sa preuve a été retirée.
    pub proposal: Option<ProposalId>,
    pub replacement: Option<String>,
}

#[derive(Debug)]
pub struct ReviewPage {
    pub report: Vec<super::ReportLine>,
    pub job: Option<String>,
    pub running: bool,
    /// Avancement lu en direct pendant la synthèse.
    pub progress: Option<crate::inference::Progress>,
    pub plans: [Plan; 3],
    pub note: NoteId,
    pub base: RevisionNumber,
    pub original: String,
    pub originals: std::collections::BTreeMap<RevisionNumber, String>,
    pub items: Vec<Inspection>,
    pub history: Vec<Reading>,
}

impl ReviewPage {
    pub fn parent(&self) -> Option<RevisionNumber> {
        self.history.last().map(|r| r.number)
    }

    pub fn accepted(&self) -> Vec<Proposal> {
        self.items
            .iter()
            .filter_map(Inspection::current)
            .filter(|p| p.review() == Review::Accepted)
            .map(|p| {
                let replacement = self
                    .history
                    .iter()
                    .find(|r| r.proposal.as_ref() == Some(p.id()))
                    .and_then(|r| r.replacement.as_ref());
                let Some(text) = replacement else {
                    return p.clone();
                };
                let mut item = Proposal::new(
                    p.id().clone(),
                    p.session().clone(),
                    p.kind().clone(),
                    text,
                    p.evidence().to_vec(),
                )
                .expect("reformulation vérifiée");
                item.decide(Decision::Accept).expect("nouvel ajout");
                item
            })
            .collect()
    }
}

impl Store {
    pub fn review_page(&self, book: &Notebook, note: &NoteId) -> Result<ReviewPage, StoreError> {
        let session = book.session(note).map_err(super::corrupt)?;
        let revision = book.current(note).map_err(super::corrupt)?;
        let original = revision
            .content()
            .blocks
            .iter()
            .map(|b| b.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        let tx = self.conn.unchecked_transaction()?;
        let mut items = self.inspect_proposals(book, session)?;
        let mut history = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT r.number,r.parent,r.base,c.proposal,c.replacement,r.template FROM readings r
                 LEFT JOIN choices c ON c.note=r.note AND c.number=r.number
                 WHERE r.note=?1 ORDER BY r.number",
            )?;
            let mut rows = stmt.query([note.as_str()])?;
            while let Some(row) = rows.next()? {
                let id: Option<String> = row.get(3)?;
                let proposal=id.filter(|id|items.iter().any(|item| matches!(item,Inspection::Visible{proposal,..} if proposal.id().as_str()==id)))
                    .map(|s|super::parse(ProposalId::new,s)).transpose()?;
                let replacement: Option<String> = if proposal.is_some() {
                    row.get(4)?
                } else {
                    None
                };
                if replacement.as_ref().is_some_and(|s| s.trim().is_empty()) {
                    return Err(StoreError::StaleReview);
                }
                history.push(Reading {
                    template: row.get(5)?,
                    number: revision_number(row.get(0)?)?,
                    parent: row
                        .get::<_, Option<i64>>(1)?
                        .map(revision_number)
                        .transpose()?,
                    base: revision_number(row.get(2)?)?,
                    proposal,
                    replacement,
                });
            }
        }
        // Un ajout accepté sur une autre note de la séance ne doit jamais être exporté ici.
        let mut elsewhere =
            tx.prepare("SELECT proposal FROM choices WHERE session=?1 AND note<>?2")?;
        let ids = elsewhere
            .query_map(params![session.as_str(), note.as_str()], |r| {
                r.get::<_, String>(0)
            })?
            .collect::<Result<std::collections::BTreeSet<_>, _>>()?;
        drop(elsewhere);
        items.retain(|i| {
            !ids.contains(
                match i {
                    Inspection::Unavailable(id) => id,
                    Inspection::Visible { proposal, .. } => proposal.id(),
                }
                .as_str(),
            )
        });
        let report = if carnet_core::report::generated(revision) {
            let block = revision
                .content()
                .blocks
                .last()
                .ok_or(StoreError::StaleReview)?;
            self.report_lines(session, revision.command().as_str(), &block.text, false)?
        } else {
            Vec::new()
        };
        tx.commit()?;
        let mut originals = std::collections::BTreeMap::new();
        for r in &history {
            if let std::collections::btree_map::Entry::Vacant(slot) = originals.entry(r.base) {
                let source = book.revision(note, r.base).map_err(super::corrupt)?;
                slot.insert(
                    source
                        .content()
                        .blocks
                        .iter()
                        .map(|b| b.text.as_str())
                        .collect::<Vec<_>>()
                        .join("\n\n"),
                );
            }
        }
        Ok(ReviewPage {
            report,
            job: self.job_message(session)?,
            running: self.running(session),
            progress: self.job_progress(session),
            plans: Template::ALL.map(|t| t.propose(&revision.content().blocks, &items, &[])),
            originals,
            note: note.clone(),
            base: revision.number(),
            original,
            items,
            history,
        })
    }

    /// Une décision est liée à la révision relue et à la dernière validation observée.
    pub fn decide(&mut self, book: &Notebook, choice: &ReviewChoice) -> Result<(), StoreError> {
        let note = &choice.note;
        let session = book.session(note).map_err(super::corrupt)?;
        if book.current(note).map_err(super::corrupt)?.number() != choice.base
            || choice
                .replacement
                .as_ref()
                .is_some_and(|s| s.trim().is_empty() || choice.decision != Decision::Accept)
        {
            return Err(StoreError::StaleReview);
        }
        let tx = self.conn.unchecked_transaction()?;
        if erasure::is_erased(&tx, session)? {
            return Err(StoreError::Erased);
        }
        let (base,parent):(i64,Option<i64>)=tx.query_row(
            "SELECT MAX(number),(SELECT MAX(number) FROM readings WHERE note=?1) FROM revisions WHERE note=?1",
            [note.as_str()],|r|Ok((r.get(0)?,r.get(1)?)))?;
        if revision_number(base)? != choice.base
            || parent.map(revision_number).transpose()? != choice.parent
        {
            return Err(StoreError::StaleReview);
        }
        let item = Self::proposals(&tx, session, Some(&choice.proposal))?
            .pop()
            .ok_or(StoreError::StaleReview)?;
        if item.review() != Review::Pending {
            return Err(StoreError::StaleReview);
        }
        let transcript = self.load_transcript(session)?;
        let inspection = Resolver::new(book, [&transcript]).inspect(item);
        if inspection.current().is_none() {
            return Err(StoreError::StaleReview);
        }
        let number = parent
            .unwrap_or(0)
            .checked_add(1)
            .ok_or(StoreError::StaleReview)?;
        let state = match choice.decision {
            Decision::Accept => "acceptee",
            Decision::Reject => "rejetee",
        };
        tx.execute(
            "INSERT INTO readings(note,number,parent,base,template) VALUES (?1,?2,?3,?4,?5)",
            params![note.as_str(), number, parent, base, choice.template.label()],
        )?;
        tx.execute(
            "INSERT INTO choices(session,proposal,note,number,replacement) VALUES (?1,?2,?3,?4,?5)",
            params![
                session.as_str(),
                choice.proposal.as_str(),
                note.as_str(),
                number,
                choice.replacement
            ],
        )?;
        tx.execute(
            "UPDATE proposals SET review=?3 WHERE session=?1 AND id=?2 AND review='attente'",
            params![session.as_str(), choice.proposal.as_str(), state],
        )?;
        tx.commit()?;
        Ok(())
    }
}
