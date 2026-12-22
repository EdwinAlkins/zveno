//! Mode `--auto` : scénario de frappe fictive injecté par `raw_input_hook`, pour relever le p95
//! sans opérateur. Les événements entrent par le même point que le clavier : le chronomètre
//! du banc les mesure comme une frappe réelle, hors attente du système et affichage physique.

use std::time::{Duration, Instant};

use eframe::egui::{self, Event, Key, Modifiers};

/// Rythme de frappe simulé : 40 caractères par seconde, au-dessus d'une frappe rapide.
pub const INTERVAL: Duration = Duration::from_millis(25);
pub const EDITS_PER_PHASE: usize = 200;
pub const SETTLE_FRAMES: u32 = 30;
pub const SETTLE_TIMEOUT: Duration = Duration::from_secs(5);
pub const LONG_NOTE_CHARS: usize = 30_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Phase {
    pub width: f32,
    pub live: bool,
    pub prefill: usize,
}

pub fn phases() -> Vec<Phase> {
    let mut out = Vec::new();
    for prefill in [0, LONG_NOTE_CHARS] {
        for width in [1100.0, 480.0] {
            for live in [false, true] {
                out.push(Phase {
                    width,
                    live,
                    prefill,
                });
            }
        }
    }
    out
}

/// Texte fictif de longueur donnée, en lignes Markdown.
pub fn long_note(chars: usize) -> String {
    let line = "- PDF — mémoire : seuil à revoir avec l'équipe, import en continu.\n";
    line.chars().cycle().take(chars).collect()
}

/// Événement numéro `n` d'une phase : surtout du texte, parfois collage, effacement, annulation.
pub fn event(n: usize) -> Event {
    let key = |key, modifiers| Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };
    match n % 50 {
        49 => key(Key::Z, Modifiers::COMMAND),
        19 | 39 => Event::Paste("\n- Action : jeu d'un million d'articles\n".into()),
        9 | 29 => key(Key::Backspace, Modifiers::NONE),
        _ => {
            let text = "Gardons le sondage, seuil ouvert à préciser. ";
            Event::Text(
                text.chars()
                    .nth(n % text.chars().count())
                    .unwrap()
                    .to_string(),
            )
        }
    }
}

pub enum State {
    Start,
    Settling { since: Instant, frames: u32 },
    Typing { sent: usize, last: Instant },
    Done,
}

pub struct Script {
    pub phases: Vec<Phase>,
    pub index: usize,
    pub state: State,
    pub width: f32,
    pub height: f32,
}

impl Script {
    pub fn new() -> Self {
        Self {
            phases: phases(),
            index: 0,
            state: State::Start,
            width: 0.0,
            height: 0.0,
        }
    }

    pub fn phase(&self) -> Option<Phase> {
        self.phases.get(self.index).copied()
    }

    /// À appeler dans `raw_input_hook` : relève la taille et ajoute au plus un événement.
    pub fn inject(&mut self, raw: &mut egui::RawInput, now: Instant) -> bool {
        if let Some(rect) = raw.screen_rect {
            self.width = rect.width();
            self.height = rect.height();
        }
        if let State::Typing { sent, last } = &mut self.state
            && *sent < EDITS_PER_PHASE
            && now.duration_since(*last) >= INTERVAL
        {
            raw.events.push(event(*sent));
            *sent += 1;
            *last = now;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eight_phases_and_a_mix_of_edits() {
        assert_eq!(phases().len(), 8);
        let events: Vec<_> = (0..EDITS_PER_PHASE).map(event).collect();
        let count = |f: fn(&Event) -> bool| events.iter().filter(|e| f(e)).count();
        assert_eq!(count(|e| matches!(e, Event::Paste(_))), 8);
        assert_eq!(count(|e| matches!(e, Event::Key { key: Key::Z, .. })), 4);
        assert_eq!(
            count(|e| matches!(
                e,
                Event::Key {
                    key: Key::Backspace,
                    ..
                }
            )),
            8
        );
        assert_eq!(long_note(LONG_NOTE_CHARS).chars().count(), LONG_NOTE_CHARS);
    }
}
