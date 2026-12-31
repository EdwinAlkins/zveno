//! C13 · Ce qui sépare un vrai silence d'une absence de son ou de texte.
//!
//! Dans un enregistrement, tout instant sans passage ni incident est un silence. Un incident
//! ne contient jamais de parole : une nature, une piste, un intervalle et une cause.
use zveno_core::{SessionId, Track};
use zveno_i18n::tr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Demandés par la personne.
    Pause,
    Stop,
    /// Veille, verrouillage, sources changées.
    Interruption,
    /// Le carnet s'est arrêté sans rien noter. Début estimé au dernier repère connu.
    Unexpected,
    /// Une piste débranchée, l'autre continue.
    Track,
    /// Le serveur audio n'a rien livré.
    NoData,
    /// Son reçu puis perdu avant la transcription.
    Lost,
    /// Parole captée, sans texte.
    Untranscribed,
}

impl Kind {
    const ALL: [(Kind, &'static str); 8] = [
        (Kind::Pause, "pause"),
        (Kind::Stop, "arret"),
        (Kind::Interruption, "coupure"),
        (Kind::Unexpected, "inattendu"),
        (Kind::Track, "piste"),
        (Kind::NoData, "absence"),
        (Kind::Lost, "perte"),
        (Kind::Untranscribed, "transcription"),
    ];

    pub(crate) fn code(self) -> &'static str {
        Self::ALL.iter().find(|(kind, _)| *kind == self).unwrap().1
    }

    pub(crate) fn parse(code: &str) -> Option<Self> {
        Self::ALL.iter().find(|(_, c)| *c == code).map(|(k, _)| *k)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Incident {
    pub kind: Kind,
    /// Aucune : les deux pistes.
    pub track: Option<Track>,
    pub start_ms: u64,
    pub end_ms: Option<u64>,
    pub cause: String,
}

/// Écritures du journal, dans l'ordre, avec les passages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    Incident(SessionId, Incident),
    /// Le son arrive de nouveau : fin des incidents encore ouverts.
    Resumed(SessionId, u64),
}

impl Incident {
    /// Une fin normale et les à-coups trop brefs pour cacher une phrase restent en base.
    pub fn notable(&self) -> bool {
        let long = |ms| self.end_ms.is_none_or(|end| end - self.start_ms >= ms);
        match self.kind {
            Kind::Pause | Kind::Stop => self.end_ms.is_some() && long(5_000),
            Kind::Interruption | Kind::Unexpected | Kind::Track | Kind::Untranscribed => true,
            Kind::NoData => long(5_000),
            Kind::Lost => long(1_000),
        }
    }

    pub fn describe(&self) -> String {
        let who = match self.track {
            Some(Track::Microphone) => tr!("me"),
            Some(Track::Output) => tr!("participants"),
            None => "",
        };
        let who = if who.is_empty() {
            String::new()
        } else {
            format!(" ({who})")
        };
        let what = match self.kind {
            Kind::Pause => tr!("pause"),
            Kind::Stop => tr!("gap-stopped"),
            Kind::Interruption => tr!("gap-interrupted"),
            Kind::Unexpected => tr!("gap-unexpected"),
            Kind::Track => tr!("gap-track"),
            Kind::NoData => tr!("gap-no-audio"),
            Kind::Lost => tr!("gap-lost"),
            Kind::Untranscribed => tr!("gap-not-transcribed"),
        };
        let length = self.end_ms.map_or(tr!("gap-until-end").into(), |end| {
            length(end - self.start_ms)
        });
        format!("{what}{who} · {length}")
    }
}

fn length(ms: u64) -> String {
    let s = ms.div_ceil(1000);
    match s {
        0..60 => format!("{s} s"),
        60..3600 if s.is_multiple_of(60) => format!("{} min", s / 60),
        60..3600 => format!("{} min {:02} s", s / 60, s % 60),
        3600..86_400 => format!("{} h {:02}", s / 3600, s / 60 % 60),
        _ => tr!(
            "gap-days",
            days = (s / 86_400).to_string(),
            hours = (s / 3600 % 24).to_string()
        ),
    }
}

/// Section ajoutée sans passer par le modèle, juste avant la mention finale du compte rendu.
pub(crate) fn annotate(report: &mut String, incidents: &[Incident]) {
    const SHOWN: usize = 20;
    let notable: Vec<_> = incidents.iter().filter(|i| i.notable()).collect();
    if notable.is_empty() {
        return;
    }
    let mut section = format!(
        "### {}\n\n{}\n\n",
        tr!("report-interruptions"),
        tr!("report-interruptions-help")
    );
    for incident in notable.iter().take(SHOWN) {
        section.push_str(&format!(
            "- {} · {}\n",
            zveno_core::report::timestamp(incident.start_ms),
            incident.describe()
        ));
    }
    if notable.len() > SHOWN {
        section.push_str(&format!(
            "- {}\n",
            tr!("report-more", count = (notable.len() - SHOWN).to_string())
        ));
    }
    section.push('\n');
    let at = report
        .rfind(zveno_core::report::footer())
        .unwrap_or(report.len());
    report.insert_str(at, &section);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn incident(kind: Kind, start_ms: u64, end_ms: Option<u64>) -> Incident {
        Incident {
            kind,
            track: None,
            start_ms,
            end_ms,
            cause: String::new(),
        }
    }

    #[test]
    fn compte_rendu_annote_avant_sa_mention_finale() {
        let footer = zveno_core::report::footer();
        let base = format!("## Compte rendu\n\nRésumé.\n\n{footer}");
        let mut same = base.clone();
        // Fin normale et à-coup de 20 ms : rien à signaler.
        annotate(
            &mut same,
            &[
                incident(Kind::Stop, 60_000, None),
                incident(Kind::Lost, 1_000, Some(1_020)),
            ],
        );
        assert_eq!(same, base);
        let mut text = base;
        annotate(
            &mut text,
            &[
                incident(Kind::Interruption, 571_000, Some(583_000)),
                incident(Kind::Stop, 700_000, Some(700_000 + 7_500_000)),
            ],
        );
        assert!(text.starts_with("## Compte rendu\n\nRésumé.\n\n### Interruptions"));
        assert!(text.contains(" · Enregistrement interrompu · 12 s\n"));
        assert!(text.contains(" · Enregistrement arrêté · 2 h 05\n"));
        assert!(text.ends_with(footer));
    }
}
