//! B03 · Surveillance de la capture : prévenir quand le carnet n'enregistre plus.
//!
//! Reproche le plus cité aux outils de prise de notes : la transcription s'arrête sans
//! prévenir. Quatre incidents sont suivis pendant une capture : pause imposée (verrouillage,
//! veille, source perdue), piste qui ne reçoit plus de son, piste numériquement muette
//! (source coupée ou mauvais périphérique) et transcription en retard. Chaque incident est
//! annoncé une fois, puis levé quand la situation revient à la normale. Une pause demandée
//! par l'utilisateur n'est pas un incident.
use carnet_core::{t, tf};
use std::time::{Duration, Instant};

use carnet_core::capture::Phase;

/// Crête sous laquelle un bloc est du silence numérique (environ -80 dBFS).
pub const SILENT_PEAK: f32 = 1e-4;
/// Silence numérique continu avant alerte.
pub const SILENT_AFTER: Duration = Duration::from_secs(120);
/// Attente d'un bloc avant alerte « aucun son reçu ».
pub const NO_SIGNAL_AFTER: Duration = Duration::from_secs(10);
/// Retard de transcription avant alerte : dernier passage transcrit, ou son en attente.
pub const LATE_AFTER: Duration = Duration::from_secs(60);

fn track_name(track: usize) -> &'static str {
    [t!("Micro", "Microphone"), t!("Son système", "System audio")][track]
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Alert {
    Paused(&'static str),
    NoSignal(usize),
    Silent(usize),
    Late,
}

impl Alert {
    pub fn code(&self) -> &'static str {
        match self {
            Alert::Paused(_) => "capture_en_pause",
            Alert::NoSignal(0) => "micro_sans_son",
            Alert::NoSignal(_) => "sortie_sans_son",
            Alert::Silent(0) => "micro_muet",
            Alert::Silent(_) => "sortie_muette",
            Alert::Late => "transcription_en_retard",
        }
    }

    pub fn title(&self) -> String {
        match self {
            Alert::Paused(_) => t!("Capture en pause", "Recording paused").into(),
            Alert::NoSignal(t) => tf!(
                "{} · aucun son reçu",
                "{} · no audio received",
                track_name(*t)
            ),
            Alert::Silent(t) => tf!(
                "{} · muet depuis 2 min",
                "{} · silent for 2 min",
                track_name(*t)
            ),
            Alert::Late => t!("Transcription en retard", "Transcription is behind").into(),
        }
    }

    pub fn detail(&self) -> String {
        match self {
            Alert::Paused(reason) => (*reason).to_owned(),
            Alert::NoSignal(_) => {
                t!("La source ne répond plus. Vérifiez le périphérique ou relancez la capture.", "The source stopped responding. Check the device or restart the recording.").into()
            }
            Alert::Silent(_) => {
                t!("Aucun son sur cette piste : micro coupé, mauvaise source ou sortie changée ?", "No sound on this track: muted microphone, wrong source or changed output?")
                    .into()
            }
            Alert::Late => {
                t!("Forte charge : le son est gardé en mémoire et sera transcrit petit à petit, même après l'arrêt.", "High load: the audio is kept in memory and will be transcribed gradually, even after you stop.").into()
            }
        }
    }
}

/// Ce que la surveillance lit à chaque passe.
#[derive(Clone, Copy, Debug)]
pub struct Reading {
    pub phase: Phase,
    pub reason: Option<&'static str>,
    pub levels: [Option<f32>; 2],
    pub waiting: [Option<Duration>; 2],
    pub missing: [bool; 2],
    pub speech_delay: Option<Duration>,
    /// Son en attente de transcription sur la piste la plus chargée. Il grandit aussi quand
    /// le décodeur ne produit plus rien, cas que le retard du dernier passage ne voit pas.
    pub pending: Duration,
}

#[derive(Default)]
pub struct Watchdog {
    silent_since: [Option<Instant>; 2],
    active: Vec<Alert>,
}

impl Watchdog {
    /// Incidents en cours, pour le bandeau.
    pub fn active(&self) -> &[Alert] {
        &self.active
    }

    /// Met à jour l'état et renvoie les incidents nouveaux, à notifier.
    pub fn update(&mut self, now: Instant, r: &Reading) -> Vec<Alert> {
        let mut current = Vec::new();
        match r.phase {
            Phase::Paused => {
                if let Some(reason) = r.reason {
                    current.push(Alert::Paused(reason));
                }
                self.silent_since = [None; 2];
            }
            Phase::Active => {
                for t in 0..2 {
                    if r.missing[t] || r.waiting[t].is_some_and(|w| w >= NO_SIGNAL_AFTER) {
                        current.push(Alert::NoSignal(t));
                        self.silent_since[t] = None;
                        continue;
                    }
                    match r.levels[t] {
                        Some(peak) if peak < SILENT_PEAK => {
                            let since = *self.silent_since[t].get_or_insert(now);
                            if now.duration_since(since) >= SILENT_AFTER {
                                current.push(Alert::Silent(t));
                            }
                        }
                        Some(_) => self.silent_since[t] = None,
                        None => {}
                    }
                }
                if r.speech_delay.is_some_and(|d| d >= LATE_AFTER) || r.pending >= LATE_AFTER {
                    current.push(Alert::Late);
                }
            }
            _ => self.silent_since = [None; 2],
        }
        let fresh = current
            .iter()
            .filter(|a| !self.active.contains(a))
            .cloned()
            .collect();
        self.active = current;
        fresh
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(phase: Phase) -> Reading {
        Reading {
            phase,
            reason: None,
            levels: [Some(0.2), Some(0.2)],
            waiting: [None; 2],
            missing: [false; 2],
            speech_delay: None,
            pending: Duration::ZERO,
        }
    }

    #[test]
    fn rien_quand_tout_va_bien_ni_pendant_une_pause_voulue() {
        let mut w = Watchdog::default();
        let t0 = Instant::now();
        for s in 0..300 {
            assert!(
                w.update(t0 + Duration::from_secs(s), &reading(Phase::Active))
                    .is_empty()
            );
        }
        assert!(w.update(t0, &reading(Phase::Paused)).is_empty());
        assert!(w.active().is_empty());
    }

    #[test]
    fn pause_imposee_annoncee_une_fois_puis_levee() {
        let mut w = Watchdog::default();
        let t0 = Instant::now();
        let mut locked = reading(Phase::Paused);
        locked.reason = Some("Session verrouillée");
        assert_eq!(
            w.update(t0, &locked),
            [Alert::Paused("Session verrouillée")]
        );
        assert!(w.update(t0 + Duration::from_secs(5), &locked).is_empty());
        assert!(
            w.update(t0 + Duration::from_secs(6), &reading(Phase::Active))
                .is_empty()
        );
        assert!(w.active().is_empty());
        // Nouvel incident : nouvelle annonce.
        assert_eq!(w.update(t0 + Duration::from_secs(7), &locked).len(), 1);
    }

    #[test]
    fn silence_numerique_apres_deux_minutes_et_retour_du_son() {
        let mut w = Watchdog::default();
        let t0 = Instant::now();
        let mut mute = reading(Phase::Active);
        mute.levels[0] = Some(0.0);
        assert!(w.update(t0, &mute).is_empty());
        assert!(w.update(t0 + Duration::from_secs(119), &mute).is_empty());
        assert_eq!(w.update(t0 + SILENT_AFTER, &mute), [Alert::Silent(0)]);
        assert!(w.update(t0 + Duration::from_secs(130), &mute).is_empty());
        w.update(t0 + Duration::from_secs(131), &reading(Phase::Active));
        assert!(w.active().is_empty());
        // Le compteur repart de zéro.
        assert!(w.update(t0 + Duration::from_secs(200), &mute).is_empty());
    }

    #[test]
    fn source_perdue_et_retard_de_transcription() {
        let mut w = Watchdog::default();
        let t0 = Instant::now();
        let mut r = reading(Phase::Active);
        r.waiting[1] = Some(Duration::from_secs(3));
        assert!(w.update(t0, &r).is_empty());
        r.waiting[1] = Some(NO_SIGNAL_AFTER);
        r.speech_delay = Some(Duration::from_secs(75));
        assert_eq!(w.update(t0, &r), [Alert::NoSignal(1), Alert::Late]);
        r.missing[0] = true;
        assert_eq!(w.update(t0, &r), [Alert::NoSignal(0)]);
    }

    #[test]
    fn decodeur_bloque_vu_par_le_son_en_attente() {
        let mut w = Watchdog::default();
        let t0 = Instant::now();
        let mut r = reading(Phase::Active);
        r.speech_delay = Some(Duration::from_secs(2));
        r.pending = Duration::from_secs(59);
        assert!(w.update(t0, &r).is_empty());
        r.pending = LATE_AFTER;
        assert_eq!(w.update(t0, &r), [Alert::Late]);
    }
}
