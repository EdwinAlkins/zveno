//! Les segments suivent le même écrivain que les notes. Ne publier qu'après accusé.
//! T05 · Le relais du thread de sauvegarde les écrit ; l'affichage lit son bilan.
use super::{Request, Zveno, theme};
use crate::capture::journal::Incident;
use crate::storage::{ChangePassage, Passage};
use eframe::egui;
use zveno_core::{SegmentId, SessionId, Stability, Track};
use zveno_core::{t, tf};

#[derive(Default)]
pub(super) struct Verbatim {
    /// T05 · Copie de l'erreur du relais. L'effacer passe par `retry_voice`.
    pub error: Option<String>,
    pub confirmed: usize,
    /// C12 · Segments refusés définitivement pendant cette capture.
    pub rejected: usize,
    pub view: Timeline,
    /// Largeur du panneau à la dernière image, pour les essais de mise en page.
    pub width: f32,
}

#[derive(Default)]
pub(super) struct Timeline {
    rows: Vec<Passage>,
    /// C13 · Ce qui n'est pas un silence, au fil des passages.
    incidents: Vec<Incident>,
    loading: bool,
    loaded: bool,
    query: String,
    selected: Option<SegmentId>,
    jump: bool,
    change: Option<ChangePassage>,
    pub saving: bool,
    pub error: Option<String>,
}

enum Line<'a> {
    Passage(&'a Passage),
    Incident(&'a Incident),
}

impl Line<'_> {
    fn start_ms(&self) -> u64 {
        match self {
            Line::Passage(p) => p.segment.start_ms,
            Line::Incident(i) => i.start_ms,
        }
    }
}

/// Même hauteur qu'un passage : la liste ne calcule que les lignes visibles.
fn incident_row(ui: &mut egui::Ui, incident: &Incident, height: f32) {
    let p = theme::palette(ui.ctx());
    let size = egui::vec2(ui.available_width(), height);
    let layout = egui::Layout::top_down(egui::Align::Min);
    ui.allocate_ui_with_layout(size, layout, |ui| {
        ui.set_min_size(size);
        ui.add_space(4.);
        ui.horizontal(|ui| {
            ui.add_space(ui.spacing().button_padding.x);
            ui.vertical(|ui| {
                let small = |text: String, color| {
                    egui::Label::new(egui::RichText::new(text).size(theme::SMALL).color(color))
                        .truncate()
                };
                ui.add(small(time(incident.start_ms), p.muted));
                ui.add(small(incident.describe(), p.signal));
                if !incident.cause.is_empty() {
                    ui.add(small(incident.cause.clone(), p.muted));
                }
            });
        });
    });
}

impl Timeline {
    pub fn unfinished(&self) -> bool {
        !self.saving && self.change.as_ref().is_some_and(|c| c.text.is_some())
    }

    fn selected(&self) -> Option<&Passage> {
        self.rows
            .iter()
            .find(|p| Some(&p.segment.id) == self.selected.as_ref())
    }

    fn listing(&mut self, ui: &mut egui::Ui) {
        let changed = ui
            .add(
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text(t!("Chercher dans la séance", "Search this session"))
                    .desired_width(f32::INFINITY),
            )
            .changed();
        let query = self.query.trim().to_lowercase();
        let hits: Vec<_> = self
            .rows
            .iter()
            // Un écho cité par un ancien compte rendu reste consultable.
            .filter(|p| !p.echo || Some(&p.segment.id) == self.selected.as_ref())
            .filter(|p| query.is_empty() || p.segment.text.to_lowercase().contains(&query))
            .collect();
        let mut lines: Vec<Line> = hits.into_iter().map(Line::Passage).collect();
        if query.is_empty() {
            for incident in self.incidents.iter().filter(|i| i.notable()) {
                let at = lines.partition_point(|l| l.start_ms() <= incident.start_ms);
                lines.insert(at, Line::Incident(incident));
            }
        }
        if lines.is_empty() {
            ui.small(if !self.loaded {
                t!("Chargement…", "Loading…")
            } else if self.rows.is_empty() {
                t!("Aucun passage enregistré.", "No passages recorded.")
            } else {
                t!("Aucun passage trouvé.", "No passages found.")
            });
            return;
        }
        // Légende puis deux lignes de phrase au plus.
        let height = ui.text_style_height(&egui::TextStyle::Body) * 3.0 + 10.0;
        // Sans passage choisi, la liste occupe tout le panneau. Sinon, elle laisse
        // la moitié basse au détail et à la correction.
        let share = if self.selected.is_some() { 0.48 } else { 1.0 };
        let mut area = egui::ScrollArea::vertical()
            .id_salt("passages")
            .auto_shrink([false, true])
            .max_height(ui.available_height() * share);
        if self.jump {
            if let Some(pos) = lines.iter().position(
                |l| matches!(l, Line::Passage(p) if Some(&p.segment.id) == self.selected.as_ref()),
            ) {
                area = area
                    .vertical_scroll_offset(pos as f32 * (height + ui.spacing().item_spacing.y));
                self.jump = false;
            }
        } else if changed {
            area = area.vertical_scroll_offset(0.);
        } else if self.selected.is_none() && query.is_empty() {
            area = area.stick_to_bottom(true);
        }
        area.show_rows(ui, height, lines.len(), |ui, range| {
            for line in &lines[range] {
                let passage = match line {
                    Line::Passage(passage) => passage,
                    Line::Incident(incident) => {
                        incident_row(ui, incident, height);
                        continue;
                    }
                };
                let s = &passage.segment;
                // Le mode truncate d'egui limite le bouton à une seule ligne.
                // Réserver la légende et deux lignes à la phrase, coupée au-delà.
                let colors = theme::palette(ui.ctx());
                let mut label = egui::text::LayoutJob::default();
                label.append(
                    &format!("{}\n", caption(passage)),
                    0.0,
                    egui::TextFormat::simple(
                        egui::FontId::proportional(theme::SMALL),
                        colors.muted,
                    ),
                );
                label.append(
                    s.text.trim().lines().next().unwrap_or(""),
                    0.0,
                    egui::TextFormat::simple(egui::FontId::proportional(theme::UI), colors.ink),
                );
                label.wrap.max_width =
                    (ui.available_width() - 2.0 * ui.spacing().button_padding.x).max(1.0);
                label.wrap.max_rows = 3;
                let galley = ui.fonts_mut(|fonts| fonts.layout_job(label));
                let response = ui.add_sized(
                    [ui.available_width(), height],
                    // L'atome extensible cale les phrases courtes à gauche au lieu de les centrer.
                    egui::Button::selectable(
                        self.selected.as_ref() == Some(&s.id),
                        (galley, egui::Atom::grow()),
                    ),
                );
                if response.clicked() {
                    // Un second clic referme le détail et rend toute la hauteur à la liste.
                    self.selected = (self.selected.as_ref() != Some(&s.id)).then(|| s.id.clone());
                }
            }
        });
    }

    fn detail(&mut self, ui: &mut egui::Ui, session: SessionId) -> bool {
        let Some(passage) = self.selected() else {
            if self.loaded && self.selected.is_some() {
                ui.label(t!("Passage introuvable.", "Passage not found."));
            }
            return false;
        };
        let s = &passage.segment;
        let end = passage
            .end_ms
            .map_or(String::new(), |ms| tf!(" · fin {}", " · end {}", time(ms)));
        ui.small(format!("{}{end} · v{}", caption(passage), s.revision.get()));
        if self.change.is_none() {
            ui.label(&s.text);
            let mut action = None;
            ui.horizontal_wrapped(|ui| {
                if ui.button(t!("Corriger", "Correct")).clicked() {
                    action = Some(Some(s.text.clone()));
                }
                if ui.button(t!("Supprimer…", "Delete…")).clicked() {
                    action = Some(None);
                }
            });
            if let Some(text) = action {
                self.change = Some(ChangePassage {
                    session,
                    id: s.id.clone(),
                    expected: s.revision,
                    text,
                });
            }
            return false;
        }
        let change = self.change.as_mut().unwrap();
        let (mut apply, mut cancel) = (false, false);
        ui.add_enabled_ui(!self.saving, |ui| {
            let (label,enabled)=if let Some(text)=&mut change.text {
                ui.add(egui::TextEdit::multiline(text).desired_width(f32::INFINITY).desired_rows(3));
                (t!("Valider la correction", "Save correction"), !text.trim().is_empty())
            } else {
                ui.label(t!("Supprimer toutes les versions de ce passage et les propositions qui le citent ? Les copies et exports existants restent inchangés.", "Delete every version of this passage and the suggestions that cite it? Existing copies and exports are not affected."));
                (t!("Supprimer le passage", "Delete passage"),true)
            };
            ui.horizontal_wrapped(|ui|{
                apply=ui.add_enabled(enabled,super::theme::primary(ui, label)).clicked();
                cancel=ui.button(t!("Annuler", "Cancel")).clicked();
            });
        });
        if cancel {
            self.change = None;
            self.error = None;
        }
        apply
    }
}

/// Temps écoulé depuis le début de la séance : « 18:12 », ou « 1:05:09 » au-delà d'une heure.
pub(super) fn time(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        zveno_core::report::timestamp(ms)
    }
}

/// L07 · Qui parle : le micro est la personne qui prend les notes, le son système les autres.
pub(super) fn speaker(track: Track) -> &'static str {
    match track {
        Track::Microphone => t!("Moi", "Me"),
        Track::Output => "Participants",
    }
}

/// En-tête d'un passage. L'état n'apparaît que s'il sort de l'ordinaire (corrigé, provisoire).
fn caption(p: &Passage) -> String {
    let source = speaker(p.segment.track);
    let state = if p.corrected {
        t!(" · Corrigé", " · Corrected")
    } else if p.segment.stability == Stability::Final {
        ""
    } else {
        t!(" · Provisoire", " · Provisional")
    };
    format!("{} · {source}{state}", time(p.segment.start_ms))
}

impl Zveno {
    pub(super) fn current_session(&self) -> Option<&SessionId> {
        let id = self.open_note()?;
        self.entries
            .iter()
            .find(|e| &e.id == id)
            .map(|e| &e.session)
    }

    pub fn show_transcript(&mut self, segment: Option<SegmentId>) {
        self.show_preview = false;
        self.show_verbatim = true;
        let view = &mut self.verbatim.view;
        if segment.is_some() && view.change.is_none() {
            view.selected = segment;
            view.query.clear();
            view.jump = true;
        }
    }

    /// Largeur du panneau du verbatim à la dernière image (0 s'il n'est pas affiché).
    pub(super) fn transcript_width(&self) -> f32 {
        self.verbatim.width
    }

    pub fn passages(&self) -> &[Passage] {
        &self.verbatim.view.rows
    }

    pub fn selected_passage(&self) -> Option<&Passage> {
        self.verbatim.view.selected()
    }

    pub(super) fn request_timeline(&mut self) {
        let view = &self.verbatim.view;
        if !self.show_verbatim || view.loaded || view.loading || view.error.is_some() {
            return;
        }
        let Some(session) = self.current_session().cloned() else {
            return;
        };
        match self.send(Request::Timeline(session)) {
            Ok(()) => self.verbatim.view.loading = true,
            Err(e) => self.verbatim.view.error = Some(e),
        }
    }

    pub(super) fn timeline_received(
        &mut self,
        session: SessionId,
        result: Result<(Vec<Passage>, Vec<Incident>), String>,
    ) {
        if self.current_session() != Some(&session) {
            return;
        }
        let view = &mut self.verbatim.view;
        view.loading = false;
        match result {
            Ok((rows, incidents)) => {
                view.rows = rows;
                view.incidents = incidents;
                view.loaded = true;
            }
            Err(e) => view.error = Some(e),
        }
    }

    pub(super) fn passage_changed(&mut self, session: SessionId, result: Result<(), String>) {
        if self.current_session() != Some(&session) {
            return;
        }
        let view = &mut self.verbatim.view;
        view.saving = false;
        match result {
            Err(e) => view.error = Some(e),
            Ok(()) => {
                self.reading.invalidate();
                self.export = None;
                if view.change.take().is_some_and(|c| c.text.is_none()) {
                    self.reading.editing = None;
                    view.selected = None;
                    view.query.clear();
                }
                view.rows.clear();
                view.loaded = false;
                view.error = None;
                self.search.invalidate();
            }
        }
    }

    pub(super) fn transcript_panel(&mut self, ui: &mut egui::Ui) {
        self.verbatim.width = ui.max_rect().width();
        let Some(session) = self.current_session().cloned() else {
            return;
        };
        let p = theme::palette(ui.ctx());
        ui.horizontal(|ui| {
            ui.heading(t!("Verbatim", "Transcript"));
            if ui.small_button(t!("Replier", "Collapse")).clicked() {
                self.show_verbatim = false;
            }
        });
        self.live_hint(ui, &session);
        self.catch_up_panel(ui, &session);
        // Le message ne sert que si le verbatim reste vide faute de transcription.
        if self.transcription.model().is_none() && self.verbatim.view.rows.is_empty() {
            theme::muted(
                ui,
                t!(
                    "Transcription non installée sur ce poste : le verbatim restera vide. Vos notes fonctionnent normalement.",
                    "Transcription is not installed on this computer: the transcript will stay empty. Your notes work normally."
                ),
                theme::SECONDARY,
            );
            self.speech_setup(ui);
        }
        let view = &mut self.verbatim.view;
        if let Some(err) = &view.error {
            ui.colored_label(p.signal, err);
            if view.change.is_none() && ui.small_button(t!("Recharger", "Reload")).clicked() {
                view.error = None;
                view.loaded = false;
            }
        }
        ui.add_enabled_ui(view.change.is_none(), |ui| view.listing(ui));
        if view.selected.is_none() {
            return;
        }
        ui.separator();
        let apply = egui::ScrollArea::vertical()
            .id_salt("detail-passage")
            .show(ui, |ui| view.detail(ui, session))
            .inner;
        if apply && let Some(change) = view.change.clone() {
            match self.send(Request::ChangePassage(change)) {
                Ok(()) => self.verbatim.view.saving = true,
                Err(e) => self.verbatim.view.error = Some(e),
            }
        }
    }

    /// T05 · Lit ce que le relais a écrit pendant que l'affichage dormait. Ne bloque pas :
    /// l'écriture elle-même ne dépend plus des images.
    pub(super) fn collect_voice(&mut self) {
        let Some(saver) = &self.saver else { return };
        let report = saver.voice_report();
        self.verbatim.error = report.error;
        self.verbatim.rejected += report.rejected;
        if report.noted {
            self.verbatim.view.loaded = false;
        }
        if report.count == 0 {
            return;
        }
        self.verbatim.confirmed += report.count;
        self.search.invalidate();
        let current = self.current_session().cloned();
        let view = &mut self.verbatim.view;
        if !view.loaded {
            return;
        }
        if report.overflow {
            // Trop de segments pour les insérer un par un : relire la séance en base.
            if report
                .saved
                .iter()
                .any(|item| Some(&item.session) == current.as_ref())
            {
                view.loaded = false;
            }
            return;
        }
        let known = view.rows.len();
        for item in report.saved {
            if Some(&item.session) != current.as_ref()
                || view.rows.iter().any(|p| p.segment.id == item.segment.id)
            {
                continue;
            }
            let index = view.rows.partition_point(|p| {
                (p.segment.start_ms, &p.segment.id) < (item.segment.start_ms, &item.segment.id)
            });
            view.rows.insert(
                index,
                Passage {
                    segment: item.segment,
                    end_ms: Some(item.end_ms),
                    corrected: false,
                    echo: false,
                },
            );
        }
        if view.rows.len() != known {
            crate::storage::mark_echoes(&mut view.rows);
        }
    }

    /// Efface l'erreur affichée et relance l'écriture du lot gardé.
    pub(super) fn retry_voice(&mut self) {
        self.verbatim.error = None;
        if let Some(saver) = &self.saver {
            saver.retry_voice();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::pcm::{Block, FRAMES, PERIOD, Stamp};
    use crate::speech::Final;
    use crate::speech::{Stream, Whisper};
    use crate::storage::Store;
    use crate::testing::{screen, temp_dir};
    use std::io::Write;
    use std::process::{Command, Stdio};
    use std::sync::{Mutex, mpsc};
    use std::time::{Duration, Instant};

    fn rendered(out: &egui::FullOutput, text: &str) -> bool {
        let prefix = text.chars().take(6).collect::<String>();
        out.shapes.iter().any(|s| {
            let egui::Shape::Text(t) = &s.shape else {
                return false;
            };
            t.galley.rows.get(1).is_some_and(|row| {
                row.text().starts_with(&prefix)
                    && row
                        .rect()
                        .translate(t.pos.to_vec2())
                        .intersect(s.clip_rect)
                        .is_positive()
            })
        })
    }

    /// T05 · Fenêtre cachée sous Wayland : aucune image, donc aucun `tick`, pendant que la
    /// parole arrive. Avant, la file de 128 débordait et les segments suivants étaient perdus.
    #[test]
    fn verbatim_ecrit_sans_aucune_image_au_dela_de_l_ancienne_borne() {
        let dir = temp_dir("t05");
        let (store, book) = Store::open(&dir).unwrap();
        // Simuler le verrou graphique détenu pendant dix minutes de parole accélérées.
        // Seul le premier réveil attend. Les suivants doivent se regrouper sans bloquer.
        let (entered, waiting) = mpsc::channel();
        let (resume, paused) = mpsc::channel::<()>();
        let mut zveno = Zveno::new(store, book, move || {
            let _ = entered.send(());
            let _ = paused.recv_timeout(Duration::from_secs(30));
        });
        zveno.new_note();
        waiting.recv_timeout(Duration::from_secs(3)).unwrap();
        let session = zveno.current_session().unwrap().clone();
        let finals = zveno.recorder.finals();
        for n in 0..300_u64 {
            let item = Final {
                session: session.clone(),
                segment: zveno_core::Segment {
                    id: SegmentId::new(format!("micro-{n}")).unwrap(),
                    revision: zveno_core::RevisionNumber::FIRST,
                    track: Track::Microphone,
                    start_ms: n * 2000,
                    stability: Stability::Final,
                    text: format!("Phrase fictive {n}"),
                },
                end_ms: n * 2000 + 1500,
            };
            finals.push(item).unwrap();
        }
        let start = Instant::now();
        while zveno.recorder.draining() {
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "verbatim non écrit"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(waiting.try_recv().is_err());
        drop(resume);
        waiting.recv_timeout(Duration::from_secs(3)).unwrap();
        // Au réveil, l'affichage relit le bilan sans rien réécrire.
        zveno.tick(Instant::now());
        assert_eq!(zveno.verbatim.confirmed, 300);
        assert!(zveno.verbatim.error.is_none());
        let (store, _) = zveno.shutdown().unwrap();
        let rows = store.timeline(&session).unwrap();
        assert_eq!(rows.len(), 300);
        assert!(
            rows.windows(2)
                .all(|w| w[0].segment.start_ms < w[1].segment.start_ms)
        );
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// C19 · Fin refusée par la base : la réunion n'est pas dite terminée, le compte rendu
    /// n'est pas lancé, puis tout reprend seul à l'heure d'arrêt d'origine.
    #[test]
    fn fin_de_reunion_annoncee_apres_son_ecriture() {
        let dir = temp_dir("c19");
        let (store, book) = Store::open(&dir).unwrap();
        let mut zveno = Zveno::new(store, book, || {});
        zveno.new_note();
        let session = zveno.current_session().unwrap().clone();
        assert!(zveno.send(Request::ReopenSession(session.clone())).is_ok());
        let base = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|f| Some(f.ok()?.path()))
            .find(|f| std::fs::read(f).is_ok_and(|b| b.starts_with(b"SQLite format 3")))
            .unwrap();
        let sql = rusqlite::Connection::open(base).unwrap();
        sql.busy_timeout(Duration::from_secs(5)).unwrap();
        // La réouverture écrit la même colonne : la panne ne doit toucher que la fin.
        let start = Instant::now();
        while !sql
            .prepare("SELECT 1 FROM capture_marks WHERE session=?1")
            .unwrap()
            .exists([session.as_str()])
            .unwrap()
        {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "réouverture bloquée"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        sql.execute_batch(
            "CREATE TRIGGER panne BEFORE UPDATE OF ended_utc_ms ON sessions
             BEGIN SELECT RAISE(FAIL,'panne fictive'); END",
        )
        .unwrap();
        let wait = |zveno: &mut Zveno, done: &dyn Fn(&Zveno) -> bool| {
            let start = Instant::now();
            while !done(zveno) {
                assert!(start.elapsed() < Duration::from_secs(5), "fin bloquée");
                zveno.tick(Instant::now());
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        zveno.capture_session = Some(session.clone());
        zveno.finish_capture(true);
        // Demande partie, pas encore confirmée.
        assert!(zveno.capturing_into(&session));
        assert!(matches!(
            zveno.closing_status(),
            Some(crate::ui::Closing::Waiting)
        ));
        let failed = |c: &Zveno| c.ending.as_ref().is_some_and(|e| e.error.is_some());
        wait(&mut zveno, &failed);
        assert!(zveno.capturing_into(&session));
        assert!(matches!(
            zveno.closing_status(),
            Some(crate::ui::Closing::Failed(_))
        ));
        let ended = || -> Option<i64> {
            sql.query_row(
                "SELECT ended_utc_ms FROM sessions WHERE id=?1",
                [session.as_str()],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(ended(), None);
        // L'échéance n'est pas atteinte : aucun envoi à chaque image.
        zveno.tick(Instant::now());
        assert!(failed(&zveno));
        sql.execute_batch("DROP TRIGGER panne").unwrap();
        let resumed = crate::ui::now_ms();
        std::thread::sleep(Duration::from_millis(5));
        zveno.retry_ending();
        wait(&mut zveno, &|c| c.ending.is_none());
        assert!(!zveno.capturing_into(&session));
        assert!(zveno.closing_status().is_none());
        assert!(ended().unwrap() <= resumed, "heure d'arrêt déplacée");
        drop(sql);
        drop(zveno.shutdown().unwrap());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn passage_refuse_visible_et_capture_marquee_incomplete() {
        let dir = temp_dir("c12-refus");
        let (store, book) = Store::open(&dir).unwrap();
        let mut zveno = Zveno::new(store, book, || {});
        zveno.new_note();
        let session = zveno.current_session().unwrap().clone();
        assert!(zveno.send(Request::ReopenSession(session.clone())).is_ok());
        zveno.capture_session = Some(session.clone());
        for (n, text) in ["Avant", " ", "Après"].into_iter().enumerate() {
            let segment = zveno_core::Segment {
                id: SegmentId::new(format!("micro-{n}")).unwrap(),
                revision: zveno_core::RevisionNumber::FIRST,
                track: Track::Microphone,
                start_ms: n as u64 * 2000,
                stability: Stability::Final,
                text: text.into(),
            };
            let item = Final {
                session: session.clone(),
                end_ms: segment.start_ms + 1500,
                segment,
            };
            zveno.recorder.finals().push(item).unwrap();
        }
        let start = Instant::now();
        while zveno.recorder.draining() {
            assert!(start.elapsed() < Duration::from_secs(5), "file bloquée");
            std::thread::sleep(Duration::from_millis(5));
        }
        // Sans `tick` : la fin de capture lit elle-même le dernier bilan.
        zveno.finish_capture(false);
        assert_eq!((zveno.verbatim.confirmed, zveno.verbatim.rejected), (2, 1));
        assert!(zveno.verbatim.error.is_none());
        let ctx = egui::Context::default();
        theme::install(&ctx, Some(egui::Theme::Light));
        let frame = |zveno: &mut Zveno| {
            let input = screen(1200., 780., vec![]);
            ctx.run_ui(input, |ui| zveno.frame(ui))
        };
        // La première image ne sert qu'à mesurer les panneaux.
        frame(&mut zveno).drop_without_applying_deltas();
        let out = frame(&mut zveno);
        let shown = out.shapes.iter().any(|s| {
            matches!(&s.shape, egui::Shape::Text(t)
                if t.galley.text().contains("refusé(s) par la base"))
        });
        out.drop_without_applying_deltas();
        assert!(shown);
        let (store, _) = zveno.shutdown().unwrap();
        assert_eq!(store.timeline(&session).unwrap().len(), 2);
        assert!(store.interrupted_captures().unwrap().contains_key(&session));
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Le panneau du verbatim ne doit pas s'élargir quand on fait défiler des passages longs.
    #[test]
    fn panneau_du_verbatim_ne_grandit_pas_au_defilement() {
        let dir = temp_dir("largeur");
        let (store, book) = Store::open(&dir).unwrap();
        let mut zveno = Zveno::new(store, book, || {});
        zveno.new_note();
        let note = zveno.open_note().unwrap().clone();
        let session = zveno.current_session().unwrap().clone();
        let (mut store, book) = zveno.shutdown().unwrap();
        for i in 0..200_u64 {
            let text = "Phrase fictive assez longue pour remplir deux lignes du panneau. "
                .repeat(1 + (i % 4) as usize)
                + if i % 7 == 0 {
                    "identifiant-tres-long-sans-espace-aucun-pour-couper-la-ligne-proprement"
                } else {
                    ""
                };
            store
                .record_final(&Final {
                    session: session.clone(),
                    segment: zveno_core::Segment {
                        id: SegmentId::new(format!("p-{i}")).unwrap(),
                        revision: zveno_core::RevisionNumber::FIRST,
                        track: if i % 2 == 0 {
                            Track::Microphone
                        } else {
                            Track::Output
                        },
                        start_ms: i * 3000,
                        stability: Stability::Final,
                        text,
                    },
                    end_ms: i * 3000 + 2000,
                })
                .unwrap();
        }
        let mut zveno = Zveno::new(store, book, || {});
        // Comme sur le poste du porteur : assistant réglé, son champ en tête du panneau.
        zveno.probe_local_engine(crate::inference::LocalConfig {
            program: dir.join("moteur-fictif"),
            model: dir.join("modele-fictif"),
            gpu: false,
            gpu_program: None,
        });
        zveno.open(&note);
        zveno.show_transcript(None);
        let ctx = egui::Context::default();
        theme::install(&ctx, Some(egui::Theme::Dark));
        let frame = |zveno: &mut Zveno, events: Vec<egui::Event>| {
            let input = screen(1200., 780., events);
            ctx.run_ui(input, |ui| zveno.frame(ui))
                .drop_without_applying_deltas();
        };
        let start = Instant::now();
        while zveno.passages().len() < 200 {
            assert!(start.elapsed() < Duration::from_secs(5));
            frame(&mut zveno, vec![]);
            std::thread::sleep(Duration::from_millis(5));
        }
        // Sans passage choisi, puis avec le détail ouvert sous la liste.
        for selected in [None, Some(SegmentId::new("p-3").unwrap())] {
            if selected.is_some() {
                zveno.show_transcript(selected);
            }
            for _ in 0..5 {
                frame(&mut zveno, vec![]);
            }
            let settled = zveno.transcript_width();
            let mut widths = vec![];
            for step in 0..120 {
                let delta = if step < 60 { 120. } else { -120. };
                frame(
                    &mut zveno,
                    vec![
                        egui::Event::PointerMoved(egui::pos2(
                            1050.,
                            300. + (step % 9) as f32 * 20.,
                        )),
                        // Pavé tactile : un peu de mouvement horizontal avec le défilement.
                        egui::Event::MouseWheel {
                            unit: egui::MouseWheelUnit::Point,
                            delta: egui::vec2(if step % 3 == 0 { 7. } else { -4. }, delta),
                            phase: egui::TouchPhase::Move,
                            source: egui::MouseWheelSource::Unknown,
                            modifiers: Default::default(),
                        },
                    ],
                );
                widths.push(zveno.transcript_width());
            }
            let max = widths.iter().copied().fold(0., f32::max);
            assert!(settled > 0.0);
            assert!(max <= settled + 0.5, "{settled} → {max} : {widths:?}");
        }
        drop(zveno.shutdown());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn deuxieme_ligne_visible_meme_si_la_phrase_est_longue() {
        let ctx = egui::Context::default();
        theme::install(&ctx, Some(egui::Theme::Light));
        let text = "Phrase synthétique ".repeat(20);
        let mut view = Timeline {
            loaded: true,
            rows: vec![Passage {
                segment: zveno_core::Segment {
                    id: SegmentId::new("fictif").unwrap(),
                    track: Track::Output,
                    start_ms: 1_124_000,
                    revision: zveno_core::RevisionNumber::FIRST,
                    stability: Stability::Final,
                    text: text.clone(),
                },
                end_ms: Some(1_125_000),
                corrected: false,
                echo: false,
            }],
            ..Default::default()
        };
        let out = ctx.run_ui(Default::default(), |ui| {
            ui.set_width(250.);
            view.listing(ui);
        });
        assert!(rendered(&out, &text));
        out.drop_without_applying_deltas();
    }

    #[test]
    fn interruption_affichee_entre_les_passages() {
        use crate::capture::journal::Kind;
        let ctx = egui::Context::default();
        theme::install(&ctx, Some(egui::Theme::Light));
        let passage = |id: &str, start_ms| Passage {
            segment: zveno_core::Segment {
                id: SegmentId::new(id).unwrap(),
                track: Track::Microphone,
                start_ms,
                revision: zveno_core::RevisionNumber::FIRST,
                stability: Stability::Final,
                text: format!("Phrase {id}"),
            },
            end_ms: None,
            corrected: false,
            echo: false,
        };
        let incident = |kind, start_ms, end_ms| Incident {
            kind,
            track: None,
            start_ms,
            end_ms,
            cause: String::new(),
        };
        let mut view = Timeline {
            loaded: true,
            rows: vec![passage("avant", 1_000), passage("après", 90_000)],
            incidents: vec![
                incident(Kind::Interruption, 5_000, Some(17_000)),
                incident(Kind::Stop, 95_000, None),
            ],
            ..Default::default()
        };
        let mut texts = |query: &str| {
            view.query = query.into();
            let out = ctx.run_ui(Default::default(), |ui| {
                ui.set_height(600.);
                view.listing(ui);
            });
            let mut found: Vec<_> = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some((t.pos.y as i32, t.galley.text().to_owned())),
                    _ => None,
                })
                .collect();
            out.drop_without_applying_deltas();
            found.sort();
            found
                .into_iter()
                .map(|(_, t)| t)
                .collect::<Vec<_>>()
                .join("|")
        };
        let all = texts("");
        let at = |text: &str| all.find(text).unwrap_or_else(|| panic!("{text} : {all}"));
        assert!(at("Phrase avant") < at("Enregistrement interrompu · 12 s"));
        assert!(at("Enregistrement interrompu · 12 s") < at("Phrase après"));
        assert!(!all.contains("arrêté"), "une fin normale ne se signale pas");
        // Une recherche ne montre que des passages.
        assert!(!texts("phrase").contains("interrompu"));
    }

    #[test]
    fn liste_pleine_hauteur_sans_passage_choisi() {
        let ctx = egui::Context::default();
        theme::install(&ctx, Some(egui::Theme::Light));
        let rows = (0..40)
            .map(|i| Passage {
                segment: zveno_core::Segment {
                    id: SegmentId::new(format!("p{i}")).unwrap(),
                    track: Track::Microphone,
                    start_ms: i * 1000,
                    revision: zveno_core::RevisionNumber::FIRST,
                    stability: Stability::Final,
                    text: format!("Ligne fictive {i}"),
                },
                end_ms: None,
                corrected: false,
                echo: false,
            })
            .collect();
        let mut view = Timeline {
            loaded: true,
            rows,
            selected: Some(SegmentId::new("p0").unwrap()),
            jump: true,
            ..Default::default()
        };
        let lowest = |view: &mut Timeline| {
            let out = ctx.run_ui(Default::default(), |ui| {
                ui.set_height(600.);
                view.listing(ui);
            });
            let y = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text().contains("Ligne fictive") => {
                        Some(t.pos.y.min(s.clip_rect.bottom()))
                    }
                    _ => None,
                })
                .fold(0.0_f32, f32::max);
            out.drop_without_applying_deltas();
            y
        };
        let half = lowest(&mut view);
        view.selected = None;
        let full = lowest(&mut view);
        assert!(half < 400.0, "liste limitée à la moitié : {half}");
        assert!(full > 500.0, "liste sur toute la hauteur : {full}");
    }

    #[test]
    fn phrases_courtes_et_longues_alignees_a_gauche() {
        let ctx = egui::Context::default();
        theme::install(&ctx, Some(egui::Theme::Light));
        let passage = |id: &str, track, text: &str| Passage {
            segment: zveno_core::Segment {
                id: SegmentId::new(id).unwrap(),
                track,
                start_ms: 46_900,
                revision: zveno_core::RevisionNumber::FIRST,
                stability: Stability::Final,
                text: text.into(),
            },
            end_ms: None,
            corrected: false,
            echo: false,
        };
        let long = "Phrase synthétique ".repeat(20);
        let mut view = Timeline {
            loaded: true,
            rows: vec![
                passage("court", Track::Microphone, "Merci."),
                passage("long", Track::Output, &long),
            ],
            selected: Some(SegmentId::new("court").unwrap()),
            ..Default::default()
        };
        let out = ctx.run_ui(Default::default(), |ui| {
            ui.set_width(300.);
            view.listing(ui);
        });
        let left = |needle: &str| {
            out.shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text().contains(needle) => Some(t.pos.x),
                    _ => None,
                })
                .unwrap()
        };
        assert!((left("Merci.") - left("Phrase synth")).abs() < 1.0);
        out.drop_without_applying_deltas();
    }

    #[test]
    fn echo_du_micro_masque_sauf_s_il_est_ouvert_depuis_une_preuve() {
        let ctx = egui::Context::default();
        theme::install(&ctx, Some(egui::Theme::Light));
        let passage = |id: &str, track, text: &str, echo| Passage {
            segment: zveno_core::Segment {
                id: SegmentId::new(id).unwrap(),
                track,
                start_ms: 1_000,
                revision: zveno_core::RevisionNumber::FIRST,
                stability: Stability::Final,
                text: text.into(),
            },
            end_ms: None,
            corrected: false,
            echo,
        };
        let mut view = Timeline {
            loaded: true,
            rows: vec![
                passage("s", Track::Output, "Phrase d'origine", false),
                passage("m", Track::Microphone, "Phrase reprise", true),
            ],
            ..Default::default()
        };
        let mut shown = |selected: Option<&str>| {
            view.selected = selected.map(|id| SegmentId::new(id).unwrap());
            let out = ctx.run_ui(Default::default(), |ui| {
                ui.set_width(300.);
                view.listing(ui);
            });
            let found = ["origine", "reprise"].map(|needle| {
                out.shapes.iter().any(|s| {
                    matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().contains(needle))
                })
            });
            out.drop_without_applying_deltas();
            found
        };
        assert_eq!(shown(None), [true, false]);
        assert_eq!(shown(Some("m")), [true, true]);
    }

    #[test]
    #[ignore = "Mesure F04 de développement, voix synthétique et modèle local requis"]
    fn frappe_et_premier_texte_visible() {
        let config = crate::speech::Config::local().unwrap();
        let mut voice = Command::new("python3")
            .args(["-B", "../../tools/voice_pcm.py", "fr", "16000"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        voice
            .stdin
            .take()
            .unwrap()
            .write_all("Nous allons garder le fichier PDF pour le projet Atlas.".as_bytes())
            .unwrap();
        let out = voice.wait_with_output().unwrap();
        assert!(out.status.success());
        let mut sound = out.stdout;
        sound.resize(sound.len() + FRAMES * 2 * 40, 0);
        let dir = temp_dir("f04");
        let (store, book) = Store::open(&dir).unwrap();
        let mut zveno = Zveno::new(store, book, || {});
        zveno.new_note();
        let note = zveno.open_note().unwrap().clone();
        let session = zveno.current_session().unwrap().clone();
        // La même charge que le banc P04, avec ici la vraie lecture SQLite.
        let (mut store, book) = zveno.shutdown().unwrap();
        const HISTORY_MS: u64 = 90 * 60 * 1000;
        for i in 0..1800 {
            let (track, text) = if i % 2 == 0 {
                (Track::Microphone, "Gardons le traitement en continu.")
            } else {
                (Track::Output, "Quel seuil mémoire pour PDF ?")
            };
            store
                .record_segment(
                    &session,
                    &zveno_core::Segment {
                        id: SegmentId::new(format!("h-{i}")).unwrap(),
                        revision: zveno_core::RevisionNumber::FIRST,
                        track,
                        start_ms: i * 3000,
                        stability: Stability::Final,
                        text: text.into(),
                    },
                )
                .unwrap();
        }
        let mut zveno = Zveno::new(store, book, || {});
        zveno.open(&note);
        zveno.show_transcript(None);
        let ctx = egui::Context::default();
        theme::install(&ctx, Some(egui::Theme::Light));
        let warm = Instant::now();
        while zveno.passages().len() < 1800 {
            assert!(warm.elapsed() < Duration::from_secs(5));
            let input = screen(1100., 720., vec![]);
            ctx.run_ui(input, |ui| zveno.frame(ui))
                .drop_without_applying_deltas();
            std::thread::sleep(Duration::from_millis(5));
        }
        let (send, recv) = mpsc::channel();
        let origin = Instant::now();
        let worker = std::thread::spawn(move || {
            let decoder = Mutex::new(Whisper::new(config));
            let mut stream =
                Stream::new(&decoder, session, "test".into(), Track::Microphone, origin);
            for (i, chunk) in sound.as_chunks::<{ 2 * FRAMES }>().0.iter().enumerate() {
                let start = origin + PERIOD * i as u32;
                let mut pcm = [0; FRAMES];
                for (pair, sample) in chunk.as_chunks::<2>().0.iter().zip(&mut pcm) {
                    *sample = i16::from_le_bytes(*pair);
                }
                let received = start + PERIOD;
                std::thread::sleep(received.saturating_duration_since(Instant::now()));
                if let Some(item) = stream
                    .push(Block {
                        stamp: Stamp {
                            start,
                            received,
                            sequence: i as u64,
                        },
                        pcm,
                        peak: 0.,
                    })
                    .unwrap()
                {
                    send.send(item).unwrap();
                    return;
                }
            }
            panic!("phrase manquante");
        });
        let mut timings = vec![];
        let mut end = None;
        let delay = loop {
            assert!(origin.elapsed() < Duration::from_secs(90), "texte absent");
            if end.is_none() {
                match recv.try_recv() {
                    Ok(mut item) => {
                        end = Some(origin + Duration::from_millis(item.end_ms));
                        item.segment.start_ms += HISTORY_MS;
                        item.end_ms += HISTORY_MS;
                        zveno.recorder.finals().push(item).unwrap();
                    }
                    Err(mpsc::TryRecvError::Disconnected) => panic!("phrase manquante"),
                    _ => {}
                }
            }
            let start = Instant::now();
            let input = screen(1100., 720., vec![egui::Event::Text("x".into())]);
            let mut out = ctx.run_ui(input, |ui| zveno.frame(ui));
            let visible = zveno.passages().last().is_some_and(|p| {
                p.segment.start_ms >= HISTORY_MS && rendered(&out, &p.segment.text)
            });
            let _ = ctx.tessellate(std::mem::take(&mut out.shapes), out.pixels_per_point);
            out.drop_without_applying_deltas();
            timings.push(start.elapsed());
            if visible {
                break end.unwrap().elapsed();
            }
            std::thread::sleep(Duration::from_millis(32));
        };
        worker.join().unwrap();
        assert_eq!(zveno.passages().len(), 1801);
        assert_eq!(zveno.text().unwrap().len(), timings.len());
        timings.sort();
        println!(
            "{} frappes · p95 {:?} · fin détectée → texte visible {:?}",
            timings.len(),
            timings[(timings.len() * 95).div_ceil(100) - 1],
            delay
        );
        drop(zveno.shutdown());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
