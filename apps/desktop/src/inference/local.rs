//! S05 · Transport local : la synthèse tourne sur le poste via tools/zveno_llama.cpp.
//!
//! Même contrat que la voie distante : le texte exact de l'aperçu entre, une réponse au
//! format de `parse_response` sort, puis le cœur valide chaque preuve. Rien ne quitte le
//! poste. Le moteur est un processus séparé : son plantage ne touche pas le carnet.
use super::Stop;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use zveno_core::{t, tf};

use crate::process::{Engine, Failure, Limits, Priority};

use serde::Deserialize;
use serde_json::json;
use zveno_core::synthesis::MAX_EVIDENCE;

use super::transport::{SynthesisRequest, Transport, TransportError};

/// Destination affichée dans l'aperçu pour la voie locale.
pub const LOCAL_DESTINATION: &str = "local";
/// Une fenêtre de plusieurs minutes prend de l'ordre d'une minute sur CPU.
const LIMITS: Limits = Limits {
    timeout: Duration::from_secs(600),
    line: 128 * 1024,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalConfig {
    pub program: PathBuf,
    pub model: PathBuf,
    pub gpu: bool,
    /// Moteur compilé pour la carte graphique (Vulkan), s'il existe.
    pub gpu_program: Option<PathBuf>,
}

/// Moteur voisin compilé pour la carte graphique : `ZVENO_LLAMA_VK`, sinon suffixé « -vk ».
fn gpu_sibling(program: &std::path::Path) -> Option<PathBuf> {
    std::env::var_os("ZVENO_LLAMA_VK")
        .map(PathBuf::from)
        .or_else(|| {
            let mut name = program.file_name()?.to_os_string();
            name.push("-vk");
            Some(program.with_file_name(name))
        })
        .and_then(super::model::absolute_file)
}

impl LocalConfig {
    /// Moteur livré avec le carnet et modèle trouvé ou téléchargé, sans variable
    /// d'environnement (voir `model`). Les variables, si présentes, l'emportent.
    pub fn discover(
        data_dir: &std::path::Path,
        chosen: Option<&std::path::Path>,
    ) -> Option<(Self, super::model::Origin)> {
        let program = super::model::find_program()?;
        let (model, origin) = super::model::find_model(data_dir, chosen)?;
        Some((Self::found(program, model), origin))
    }

    fn found(program: PathBuf, model: PathBuf) -> Self {
        Self {
            gpu_program: gpu_sibling(&program),
            program,
            model,
            gpu: super::model::vulkan_requested(),
        }
    }

    /// `ZVENO_LLAMA` et `ZVENO_LLAMA_MODELE`, chemins absolus vers des fichiers existants.
    pub fn from_env() -> Option<Self> {
        let file = |variable| super::model::absolute_file(std::env::var_os(variable)?.into());
        Some(Self::found(
            file("ZVENO_LLAMA")?,
            file("ZVENO_LLAMA_MODELE")?,
        ))
    }
}

use super::context::{Window, windows};
use zveno_core::synthesis::{MAX_ITEMS, MAX_TEXT_CHARS};
const WINDOW: usize = 60;
const CONTEXT: usize = zveno_application::CONTEXT_BYTES;

/// Marques d'engagement, en français et en anglais. Même liste que `ENGAGEMENT` dans
/// tools/synthesis_window.py : les garder identiques. Une action n'est gardée que si un
/// passage cité en contient une : sans elle, le modèle prend des idées pour des tâches.
const ENGAGEMENT: &[&str] = &[
    "je vais",
    "j'vais",
    "je m'occupe",
    "je m'en occupe",
    "je me charge",
    "je prépare",
    "je fais",
    "je t'envoie",
    "je vous envoie",
    "je dois",
    "tu vas",
    "tu peux",
    "tu dois",
    "vous allez",
    "vous pouvez",
    "vous devez",
    "il faut que",
    "on doit",
    "à faire",
    "chargé de",
    "chargée de",
    "s'occupe de",
    "se charge de",
    "i'll",
    "i will",
    "i'm going to",
    "i am going to",
    "you'll",
    "you will",
    "will you",
    "can you",
    "could you",
    "you're going to",
    "you are going to",
    "you need to",
    "you have to",
    "we need to",
    "we have to",
    "i have to",
    "i need to",
    "let me",
    "your job",
    "your task",
    "responsible for",
    "will be working",
    "will work on",
    "gonna",
    "we'll",
    "we will",
    "on va",
    "on s'occupe",
    "je m'en charge",
    "tu t'occupes",
    "vous vous occupez",
    "tu te charges",
    "vous vous chargez",
    "are going to",
    // Français courant : tâche confiée à un tiers, ou échéance dite avec elle.
    "dois",
    "doit",
    "doivent",
    "devra",
    "devras",
    "devrez",
    "devront",
    "s'en occupe",
    "s'en charge",
    "j'envoie",
    "je l'envoie",
    "peux-tu",
    "pouvez-vous",
    "lundi",
    "mardi",
    "mercredi",
    "jeudi",
    "vendredi",
    "samedi",
    "dimanche",
    "demain",
    "d'ici",
    // Mêmes tournures en anglais.
    "must",
    "has to",
    "needs to",
    "is going to",
    "take care of",
    "takes care of",
    "in charge of",
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
    "tomorrow",
];

/// Le passage exprime-t-il un engagement ou une tâche confiée ? Mots entiers seulement.
pub(super) fn committed(text: &str) -> bool {
    let norm = text
        .to_lowercase()
        .replace('’', "'")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric) || c == Some('_');
    ENGAGEMENT.iter().any(|m| {
        norm.match_indices(m).any(|(i, _)| {
            !word(norm[..i].chars().next_back()) && !word(norm[i + m.len()..].chars().next())
        })
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EngineReply {
    propositions: Vec<EngineItem>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EngineItem {
    #[serde(rename = "type")]
    kind: String,
    texte: String,
    preuves: Vec<usize>,
}

fn decode<T: serde::de::DeserializeOwned>(reply: &str) -> Result<T, TransportError> {
    if reply.len() > super::MAX_RESPONSE_BYTES {
        return Err(TransportError::InvalidResponse);
    }
    serde_json::from_str(reply).map_err(|_| TransportError::InvalidResponse)
}

impl EngineItem {
    /// Première limite dépassée, en code fixe pour le journal.
    fn fault(&self, catchup: bool) -> Option<&'static str> {
        if !(matches!(
            self.kind.as_str(),
            "decision" | "action" | "question_ouverte"
        ) || catchup && self.kind == "point")
        {
            Some("type_inconnu")
        } else if self.texte.trim().is_empty() {
            Some("texte_vide")
        } else if self.texte.chars().count() > MAX_TEXT_CHARS {
            Some("texte_trop_long")
        } else if self.preuves.is_empty() {
            Some("sans_preuve")
        } else if self.preuves.len() > MAX_EVIDENCE {
            Some("trop_de_preuves")
        } else {
            None
        }
    }

    fn check(&self, catchup: bool) -> Result<(), TransportError> {
        match self.fault(catchup) {
            Some(_) => Err(TransportError::InvalidResponse),
            None => Ok(()),
        }
    }
}

/// Une citation doit désigner un fragment de cette fenêtre, même si le numéro
/// existe ailleurs. Son extrait est la tranche exacte envoyée, jamais un préfixe inventé.
#[derive(Default)]
pub(super) struct Responses {
    items: Vec<serde_json::Value>,
    kept: std::collections::BTreeSet<(String, String, Vec<usize>)>,
}
impl Responses {
    pub fn add(&mut self, window: &Window<'_>, reply: &str) -> Result<(), TransportError> {
        let reply: EngineReply = decode(reply)?;
        if reply.propositions.len() > MAX_ITEMS {
            return Err(TransportError::InvalidResponse);
        }
        for mut item in reply.propositions {
            item.check(false)?;
            item.preuves.sort_unstable();
            item.preuves.dedup();
            let cited = item
                .preuves
                .iter()
                .map(|n| {
                    window
                        .fragments
                        .iter()
                        .find(|f| f.number == *n)
                        .ok_or(TransportError::InvalidResponse)
                })
                .collect::<Result<Vec<_>, _>>()?;
            let text = item.texte.trim().to_owned();
            if (item.kind == "action" && !cited.iter().any(|f| committed(f.quote)))
                || !self
                    .kept
                    .insert((item.kind.clone(), text.clone(), item.preuves))
            {
                continue;
            }
            let evidence: Vec<_> = cited.iter().map(|f|
                json!({"source":f.source.label,"revision":f.source.revision(),"extrait":f.quote})).collect();
            self.items
                .push(json!({"type":item.kind,"texte":text,"preuves":evidence}));
            if self.items.len() > MAX_ITEMS {
                return Err(TransportError::InvalidResponse);
            }
        }
        Ok(())
    }
    pub fn finish(self) -> Result<Vec<u8>, TransportError> {
        let bytes = serde_json::to_vec(&json!({"propositions":self.items})).expect("JSON");
        if bytes.len() > super::MAX_RESPONSE_BYTES {
            return Err(TransportError::InvalidResponse);
        }
        Ok(bytes)
    }
}

/// Un seul processus par moteur, partagé par les tâches.
pub struct LocalTransport {
    config: LocalConfig,
    engine: Arc<Slot>,
    stop: Stop,
    background: bool,
}

/// Le moteur et les demandes de la personne en attente. Un traitement de fond rend le moteur
/// après chaque tranche et ne le reprend que si personne n'attend.
#[derive(Default)]
struct Slot {
    engine: Mutex<Option<Engine>>,
    waiting: AtomicUsize,
}

/// Demande comptée jusqu'à l'obtention du moteur, y compris si elle est annulée.
struct Waiting<'a>(&'a AtomicUsize);

impl<'a> Waiting<'a> {
    fn new(count: &'a AtomicUsize) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(count)
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl std::fmt::Debug for LocalTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalTransport")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl LocalTransport {
    /// Profil de l'aperçu pour la voie locale : aucune limite pratique, aucun coût.
    pub fn profile(&self) -> crate::inference::Simulation {
        crate::inference::Simulation {
            destination: LOCAL_DESTINATION.into(),
            model: self
                .config
                .model
                .file_name()
                .map_or("local".into(), |n| n.to_string_lossy().into_owned()),
            max_input_bytes: 4 * 1024 * 1024,
            micro_euros_per_kb: 0,
        }
    }

    pub fn config(&self) -> &LocalConfig {
        &self.config
    }

    pub fn new(config: LocalConfig) -> Self {
        Self {
            config,
            engine: Arc::default(),
            stop: Stop::default(),
            background: false,
        }
    }
}

/// L01 · Passages au plus envoyés pour un rattrapage : le contexte du moteur est borné.
const CATCHUP_LINES: usize = 250;

pub use zveno_application::{CatchUp, CatchUpPoint};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CatchUpReply {
    resume: String,
    points: Vec<EngineItem>,
}

impl CatchUpReply {
    fn oversized(&self) -> Option<&'static str> {
        if self.points.len() > MAX_ITEMS {
            Some("trop_de_points")
        } else if self.resume.chars().count() > 2048 {
            Some("resume_trop_long")
        } else {
            None
        }
    }
}

fn catch_up_body(notes: &[String], passages: &[String]) -> Result<String, TransportError> {
    let mut head = String::from("MODE rattrapage\n");
    if !notes.is_empty() {
        head.push_str(t!(
            "Notes personnelles, prises à part. Ce ne sont pas des propos tenus :\n",
            "Personal notes, taken separately. Nobody said these words in the meeting:\n"
        ));
        for note in notes {
            head.push_str(&format!("- {}\n", one_line(note)?));
        }
        head.push_str(t!("Relève en priorité ce que la transcription dit de ces sujets. N'écris rien qui figure seulement dans ces notes.\n\n", "Focus first on what the transcript says about these topics. Do not write anything that appears only in these notes.\n\n"));
    }
    numbered(&head, passages, CONTEXT)
}

pub(super) fn numbered(
    head: &str,
    passages: &[String],
    limit: usize,
) -> Result<String, TransportError> {
    if passages.len() > CATCHUP_LINES {
        return Err(TransportError::Context);
    }
    let mut body = tf!("{head}Transcription :\n", "{head}Transcript:\n");
    for (i, text) in passages.iter().enumerate() {
        if text.len() > limit {
            return Err(TransportError::Context);
        }
        body.push_str(&format!(
            "[{}] {}\n",
            i + 1,
            text.replace(['\n', '\r'], " ")
        ));
        if body.len() > limit {
            return Err(TransportError::Context);
        }
    }
    Ok(body)
}

fn indices(mut numbers: Vec<usize>, count: usize) -> Result<Vec<usize>, TransportError> {
    if numbers.len() > MAX_EVIDENCE || numbers.iter().any(|n| !(1..=count).contains(n)) {
        return Err(TransportError::InvalidResponse);
    }
    numbers.sort_unstable();
    numbers.dedup();
    Ok(numbers.into_iter().map(|n| n - 1).collect())
}

/// Un point invalide est écarté et noté au journal, les autres sont gardés. Si aucun ne tient,
/// la réponse est refusée : une tranche plus courte peut réussir.
pub(super) fn catch_up_reply(reply: &str, count: usize) -> Result<CatchUp, TransportError> {
    let reply: CatchUpReply = decode(reply)?;
    if reply.oversized().is_some() {
        return Err(TransportError::InvalidResponse);
    }
    let total = reply.points.len();
    let mut points = Vec::new();
    for item in reply.points {
        let cause = match item.fault(true) {
            Some(cause) => cause,
            None => match indices(item.preuves, count) {
                Ok(passages) => {
                    points.push(CatchUpPoint {
                        kind: item.kind,
                        text: item.texte.trim().into(),
                        passages,
                    });
                    continue;
                }
                Err(_) => "preuve_hors_extrait",
            },
        };
        crate::log::warn(
            "moteur.point_ecarte",
            &[("cause", cause.into()), ("points", total.into())],
        );
    }
    if total > 0 && points.is_empty() {
        return Err(TransportError::InvalidResponse);
    }
    Ok(CatchUp {
        summary: reply.resume.trim().into(),
        points,
    })
}

/// Gain mesuré de la carte graphique : durée sur processeur et sur carte graphique.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Speed {
    pub cpu: std::time::Duration,
    pub gpu: std::time::Duration,
}

impl Speed {
    /// La carte graphique vaut la peine si elle fait gagner au moins 20 % du temps.
    pub fn worth_it(&self) -> bool {
        self.gpu.as_secs_f64() <= self.cpu.as_secs_f64() * 0.8
    }
}

/// Mesure les deux moteurs sur une question fictive fixe (chargement compris), l'un après
/// l'autre. Compter une vingtaine de secondes par moteur sur un portable.
pub fn measure_speed(config: &LocalConfig) -> Result<Speed, TransportError> {
    let passages: Vec<String> = [
        "On reprend la préparation de la fête du quartier.",
        "Pour le budget, on a validé quinze mille euros pour le premier trimestre.",
        "On garde la réunion du mardi jusqu'en mars.",
        "Marc prévient la mairie avant vendredi.",
    ]
    .map(String::from)
    .to_vec();
    let timed = |gpu: bool| -> Result<std::time::Duration, TransportError> {
        let transport = LocalTransport::new(LocalConfig {
            gpu,
            ..config.clone()
        });
        let start = std::time::Instant::now();
        transport.ask("Qu'a-t-on dit sur le budget ?", &passages)?;
        Ok(start.elapsed())
    };
    let cpu = timed(false)?;
    let gpu = timed(true)?;
    Ok(Speed { cpu, gpu })
}

/// L02 · Réponse à une question libre, avec les passages cités (index dans la liste).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub text: String,
    pub passages: Vec<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AnswerReply {
    reponse: String,
    preuves: Vec<usize>,
}

/// Question ramenée à une ligne et bornée : elle ne peut pas imiter l'en-tête.
pub(super) fn one_line(question: &str) -> Result<String, TransportError> {
    let line = question.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > 500 {
        return Err(TransportError::Context);
    }
    Ok(line)
}

fn question_body(question: &str, passages: &[String]) -> Result<String, TransportError> {
    let question = one_line(question)?;
    numbered(
        &tf!(
            "MODE question\nQuestion : {question}\n\n",
            "MODE question\nQuestion: {question}\n\n"
        ),
        passages,
        CONTEXT,
    )
}

/// Lieu de calcul du moteur local, tel qu'il est affiché (« calculé sur cet ordinateur »).
pub fn local_place() -> &'static str {
    t!("cet ordinateur", "this computer")
}

/// L01 et L02 · Rattrapage et questions, sur le poste ou chez le fournisseur réglé.
pub trait Assistant {
    fn catch_up(&self, passages: &[String]) -> Result<CatchUp, TransportError>;
    /// C21 · Avec les notes personnelles. Seul le moteur local les lit : toute autre voie
    /// garde cette version, qui les ignore.
    fn catch_up_noted(
        &self,
        _notes: &[String],
        passages: &[String],
    ) -> Result<CatchUp, TransportError> {
        self.catch_up(passages)
    }
    fn ask(&self, question: &str, passages: &[String]) -> Result<Answer, TransportError>;
    /// Où part le texte : « cet ordinateur » ou l'hôte du fournisseur.
    fn place(&self) -> String;
}

impl Assistant for LocalTransport {
    fn catch_up(&self, passages: &[String]) -> Result<CatchUp, TransportError> {
        LocalTransport::catch_up(self, passages)
    }
    fn catch_up_noted(
        &self,
        notes: &[String],
        passages: &[String],
    ) -> Result<CatchUp, TransportError> {
        self.summarize(notes, passages)
    }
    fn ask(&self, question: &str, passages: &[String]) -> Result<Answer, TransportError> {
        LocalTransport::ask(self, question, passages)
    }
    fn place(&self) -> String {
        local_place().into()
    }
}

/// Sans passage, aucune voie n'interroge son moteur.
pub(super) fn nothing_to_answer() -> Answer {
    Answer {
        text: t!(
            "Rien n'a encore été transcrit dans cette séance.",
            "Nothing has been transcribed in this session yet."
        )
        .into(),
        passages: Vec::new(),
    }
}

pub(super) fn nothing_to_catch_up() -> CatchUp {
    CatchUp {
        summary: t!(
            "Rien n'a été transcrit sur cette période.",
            "Nothing was transcribed during this period."
        )
        .into(),
        points: Vec::new(),
    }
}

pub(super) fn answer_reply(reply: &str, count: usize) -> Result<Answer, TransportError> {
    let reply: AnswerReply = decode(reply)?;
    if reply.reponse.trim().is_empty() || reply.reponse.chars().count() > 2048 {
        return Err(TransportError::InvalidResponse);
    }
    Ok(Answer {
        text: reply.reponse.trim().into(),
        passages: indices(reply.preuves, count)?,
    })
}

impl LocalTransport {
    pub(crate) fn scoped(&self, stop: Stop) -> Self {
        Self {
            config: self.config.clone(),
            engine: self.engine.clone(),
            stop,
            background: self.background,
        }
    }

    /// Traitement que personne n'attend devant l'écran : il laisse passer les questions.
    pub(crate) fn in_background(mut self) -> Self {
        self.background = true;
        self
    }

    fn acquire(
        &self,
        stop: &Stop,
        background: bool,
    ) -> Result<std::sync::MutexGuard<'_, Option<Engine>>, TransportError> {
        let started = std::time::Instant::now();
        let _waiting = (!background).then(|| Waiting::new(&self.engine.waiting));
        loop {
            stop.check()?;
            if started.elapsed() >= LIMITS.timeout {
                return Err(TransportError::Engine);
            }
            if !background || self.engine.waiting.load(Ordering::SeqCst) == 0 {
                match self.engine.engine.try_lock() {
                    Ok(slot) => return Ok(slot),
                    Err(std::sync::TryLockError::Poisoned(_)) => {
                        return Err(TransportError::Engine);
                    }
                    Err(std::sync::TryLockError::WouldBlock) => {}
                }
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    /// Un échange avec le moteur, relancé s'il s'était arrêté.
    fn turn(&self, body: &str, stop: &Stop, background: bool) -> Result<String, TransportError> {
        let mut slot = self.acquire(stop, background)?;
        // Après un échec, l'emplacement reste vide : le prochain appel repart d'un moteur neuf.
        let mut engine = match slot.take() {
            Some(engine) => engine,
            None => start(&self.config, stop)?,
        };
        // Langue de la consigne et de la réponse, lue seulement en tête de la demande.
        let body = &format!("LANGUE {}\n{body}", zveno_core::lang::lang().key());
        let header = format!("{}\n", body.len());
        let reply = engine.exchange_yielding(
            &[header.as_bytes(), body.as_bytes()],
            stop,
            // Ne pas suspendre une tranche dont une question attend la fin.
            &|| background && self.engine.waiting.load(Ordering::SeqCst) == 0,
        )?;
        *slot = Some(engine);
        Ok(reply)
    }

    fn ask_engine(&self, body: &str) -> Result<String, TransportError> {
        self.turn(body, &self.stop, self.background)
    }

    /// L02 · Réponse courte et citée à une question sur les passages fournis.
    pub fn ask(&self, question: &str, passages: &[String]) -> Result<Answer, TransportError> {
        if passages.is_empty() {
            return Ok(nothing_to_answer());
        }
        let body = question_body(question, passages)?;
        let reply = self.ask_engine(&body)?;
        answer_reply(&reply, passages.len())
    }

    /// L01 · Résumé des passages fournis (les dernières minutes), sur le poste.
    pub fn catch_up(&self, passages: &[String]) -> Result<CatchUp, TransportError> {
        self.summarize(&[], passages)
    }

    fn summarize(&self, notes: &[String], passages: &[String]) -> Result<CatchUp, TransportError> {
        if passages.is_empty() {
            return Ok(nothing_to_catch_up());
        }
        let body = catch_up_body(notes, passages)?;
        let reply = self.ask_engine(&body)?;
        catch_up_reply(&reply, passages.len()).inspect_err(|_| {
            crate::log::warn(
                "moteur.reponse_refusee",
                &[
                    ("moteur", "llama".into()),
                    ("cause", refusal(&reply).into()),
                    ("passages", passages.len().into()),
                    ("octets", reply.len().into()),
                ],
            );
        })
    }
}

/// Cause d'un refus, pour le journal. Rien du contenu n'y figure.
fn refusal(reply: &str) -> &'static str {
    match serde_json::from_str::<CatchUpReply>(reply) {
        // Le moteur s'arrête à sa limite de sortie sans fermer le JSON.
        Err(e) if e.is_eof() => "json_coupe",
        Err(_) => "json_illisible",
        Ok(reply) => reply.oversized().unwrap_or("aucun_point_valide"),
    }
}

impl Transport for LocalTransport {
    fn send(&self, request: &SynthesisRequest) -> Result<Vec<u8>, TransportError> {
        if request.destination != LOCAL_DESTINATION {
            return Err(TransportError::DestinationNotAllowed);
        }
        let windows = windows(&request.sources, WINDOW, CONTEXT)?;
        let stop = &request.progress.stop;
        let mut replies = Responses::default();
        request.progress.start(windows.len());
        for window in windows {
            let reply = self.turn(&window.text, stop, true)?;
            replies.add(&window, &reply)?;
            request.progress.step();
        }
        replies.finish()
    }
}

fn start(config: &LocalConfig, stop: &Stop) -> Result<Engine, TransportError> {
    let program = match (&config.gpu_program, config.gpu) {
        (Some(gpu), true) => gpu,
        _ => &config.program,
    };
    let mut command = Command::new(program);
    command.arg(&config.model);
    if config.gpu {
        command.arg("--gpu");
    }
    Ok(Engine::start(command, Priority::Background, LIMITS, stop)?)
}

impl From<Failure> for TransportError {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Cancelled => Self::Interrupted,
            _ => Self::Engine,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inference::parse_response;

    #[test]
    fn annulation_interrompt_un_moteur_bloque() {
        let dir = std::env::temp_dir().join(format!("zveno-c04-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let marker = dir.join("pret");
        let engine = LocalTransport::new(fake(
            &dir,
            &format!(
                "#!/bin/sh\nprintf '1\\t1\\t1\\tready\\n'\nread n || exit 0\ntouch '{}'\nexec sleep 30\n",
                marker.display()
            ),
        ));
        let stop = engine.stop.clone();
        let worker = std::thread::spawn(move || engine.ask("?", &["Test".into()]));
        let start = std::time::Instant::now();
        while !marker.exists() {
            assert!(start.elapsed() < Duration::from_secs(3));
            std::thread::sleep(Duration::from_millis(10));
        }
        stop.cancel();
        assert_eq!(worker.join().unwrap(), Err(TransportError::Interrupted));
        assert!(start.elapsed() < Duration::from_secs(4));
        std::fs::remove_dir_all(dir).unwrap();
    }

    use crate::inference::context::source;

    #[test]
    fn fenetres_rappellent_les_notes_et_gardent_les_numeros_de_la_reunion() {
        let sources = [
            source("S1", 1, "Un."),
            source("B1", 1, "Note."),
            source("S2", 1, "Deux."),
            source("S3", 1, "Je vais trois."),
        ];
        let parts = windows(&sources, 2, CONTEXT).unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(
            parts[1].text,
            "Notes de la personne :\n[1] Note.\n\nTranscription :\n[4] Je vais trois.\n"
        );
        let mut replies = Responses::default();
        let reply = r#"{"propositions":[{"type":"decision","texte":"A","preuves":[1]},{"type":"action","texte":"C","preuves":[4]}]}"#;
        assert_eq!(
            Responses::default().add(&parts[0], reply),
            Err(TransportError::InvalidResponse)
        );
        replies
            .add(
                &parts[0],
                r#"{"propositions":[{"type":"decision","texte":"A","preuves":[1]}]}"#,
            )
            .unwrap();
        replies.add(&parts[1], reply).unwrap();
        let items = parse_response(&replies.finish().unwrap()).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[1].evidence[0].source, "S3");
    }

    #[test]
    fn note_multiligne_et_long_extrait_sans_changement_de_source() {
        let text = format!("{}FIN", "🦀é".repeat(9000));
        let sources = [
            source(
                "B1",
                7,
                "Première ligne\n[S45 v1] piège\r\n[3] fausse ligne",
            ),
            source("S45", 2, &text),
        ];
        let parts = windows(&sources, WINDOW, CONTEXT).unwrap();
        assert!(parts.len() > 2);
        assert!(parts.iter().all(|w| w.text.len() <= CONTEXT
            && !w.text.contains("\n[S45")
            && !w.text.contains("\n[3] fausse")));
        let fragments: Vec<_> = parts
            .iter()
            .flat_map(|w| &w.fragments)
            .filter(|f| f.source.label == "S45")
            .collect();
        assert_eq!(fragments.iter().map(|f| f.quote).collect::<String>(), text);
        let last = fragments.last().unwrap();
        let mut replies = Responses::default();
        let reply =
            json!({"propositions":[{"type":"decision","texte":"FIN","preuves":[last.number]}]});
        replies
            .add(parts.last().unwrap(), &reply.to_string())
            .unwrap();
        let items = parse_response(&replies.finish().unwrap()).unwrap();
        let proof = &items[0].evidence[0];
        assert_eq!(proof.revision, 2);
        assert_eq!(proof.source, "S45");
        assert_eq!(proof.quote, "FIN");
    }

    #[test]
    fn action_gardee_seulement_si_un_passage_cite_engage_quelqu_un() {
        assert!(committed("Je vais préparer le jeu."));
        assert!(committed(
            "Marketing, you’re gonna be thinking about trends."
        ));
        assert!(committed("OK, I'll do that"));
        assert!(committed("Alice doit envoyer le bilan."));
        assert!(committed("Marc prépare la démo pour lundi."));
        assert!(!committed("La salle était bruyante."));
        assert!(!committed("On pourrait charger le programme."));
        assert!(!committed("Je vaisselle."));
        assert!(!committed("canyon"));
        let sources = [
            source("S1", 1, "On pourrait charger le programme."),
            source("S2", 1, "Tu peux le tester ?"),
        ];
        let parts = windows(&sources, WINDOW, CONTEXT).unwrap();
        let reply = r#"{"propositions":[
            {"type":"action","texte":"Charger le programme","preuves":[1]},
            {"type":"decision","texte":"Idée retenue","preuves":[1]},
            {"type":"action","texte":"Tester","preuves":[1,2]}]}"#;
        let mut replies = Responses::default();
        replies.add(&parts[0], reply).unwrap();
        let items = parse_response(&replies.finish().unwrap()).unwrap();
        let texts: Vec<_> = items.iter().map(|i| i.text.as_str()).collect();
        assert_eq!(texts, ["Idée retenue", "Tester"]);
    }

    #[test]
    fn depassement_signale_et_citations_hors_fenetre_refusees() {
        let passages: Vec<String> = (0..260).map(|i| format!("Phrase {i}.")).collect();
        assert_eq!(catch_up_body(&[], &passages), Err(TransportError::Context));
        assert_eq!(
            catch_up_body(&[], &["é".repeat(CONTEXT)]),
            Err(TransportError::Context)
        );
        let reply = r#"{"resume":" Deux phrases. ","points":[{"type":"decision","texte":"Envoi","preuves":[2,2,1]}]}"#;
        let got = catch_up_reply(reply, 2).unwrap();
        assert_eq!(got.points[0].passages, [0, 1]);
        for bad in [
            "{}".to_owned(),
            reply.replace("2,2,1", "1,3"),
            reply.replace("decision", "autre"),
            reply.replace("2,2,1", ""),
            reply.replace("2,2,1", "0"),
            reply.replace("Envoi", ""),
            reply.replace("resume", "autre"),
        ] {
            assert_eq!(
                catch_up_reply(&bad, 2),
                Err(TransportError::InvalidResponse)
            );
        }
        let cut = &reply[..reply.len() - 4];
        assert_eq!(catch_up_reply(cut, 2), Err(TransportError::InvalidResponse));
        assert_eq!(refusal(cut), "json_coupe");
        assert_eq!(refusal("{}"), "json_illisible");
        assert_eq!(refusal(&reply.replace("2,2,1", "")), "aucun_point_valide");
        let long = reply.replace("Deux phrases.", &"é".repeat(2049));
        assert_eq!(
            catch_up_reply(&long, 2),
            Err(TransportError::InvalidResponse)
        );
        assert_eq!(refusal(&long), "resume_trop_long");
    }

    #[test]
    fn point_invalide_ecarte_sans_perdre_les_autres() {
        let reply = |evidence: &str| {
            format!(
                r#"{{"resume":"Résumé.","points":[{{"type":"point","texte":"Écarté","preuves":[{evidence}]}},{{"type":"action","texte":"Gardé","preuves":[2]}}]}}"#
            )
        };
        for bad in ["", "1,2,1,2,1,2,1,2,1", "3", "0"] {
            let got = catch_up_reply(&reply(bad), 2).unwrap();
            assert_eq!(got.summary, "Résumé.");
            assert_eq!(got.points.len(), 1, "{bad}");
            assert_eq!(got.points[0].text, "Gardé");
            assert_eq!(got.points[0].passages, [1]);
        }
        assert_eq!(catch_up_reply(&reply("1"), 2).unwrap().points.len(), 2);
        let none = catch_up_reply(r#"{"resume":"Rien.","points":[]}"#, 2).unwrap();
        assert!(none.points.is_empty());
    }

    #[test]
    fn reponse_du_moteur_traduite_en_preuves_verifiables() {
        let sources = [
            source("S45", 1, "Finalement on garde le sondage."),
            source("S46", 3, "Je prépare un jeu."),
        ];
        let parts = windows(&sources, WINDOW, CONTEXT).unwrap();
        let reply = r#"{"propositions":[
            {"type":"decision","texte":" Garder le sondage ","preuves":[1,1]},
            {"type":"action","texte":"Préparer un jeu","preuves":[2]}]}"#;
        let mut replies = Responses::default();
        replies.add(&parts[0], reply).unwrap();
        let items = parse_response(&replies.finish().unwrap()).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].text, "Garder le sondage");
        assert_eq!(items[0].evidence.len(), 1);
        assert_eq!(items[0].evidence[0].source, "S45");
        assert_eq!(
            items[0].evidence[0].quote,
            "Finalement on garde le sondage."
        );
        assert_eq!(items[1].evidence[0].revision, 3);
        for bad in [
            "{}".to_owned(),
            reply.replace("1,1", "1,9"),
            reply.replace("decision", "point"),
            reply.replace("1,1", ""),
            reply.replace("propositions", "données"),
            reply.replace("Garder le sondage", &"x".repeat(501)),
        ] {
            assert_eq!(
                Responses::default().add(&parts[0], &bad),
                Err(TransportError::InvalidResponse)
            );
        }
    }

    fn fake(dir: &std::path::Path, script: &str) -> LocalConfig {
        use std::os::unix::fs::PermissionsExt;
        let program = dir.join("moteur");
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Un autre test peut forker pendant l'écriture : le script reste « occupé » (ETXTBSY)
        // le temps que ce processus fasse son exec. Attendre qu'il soit exécutable.
        for _ in 0..100 {
            match std::process::Command::new(&program)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .status()
            {
                Err(e) if e.raw_os_error() == Some(26) => {
                    std::thread::sleep(std::time::Duration::from_millis(10))
                }
                _ => break,
            }
        }
        LocalConfig {
            program,
            model: dir.join("modele.gguf"),
            gpu: false,
            gpu_program: None,
        }
    }

    fn request(destination: &str) -> SynthesisRequest {
        SynthesisRequest {
            body: "[S45 v1] Finalement on garde le sondage.\n".into(),
            destination: destination.into(),
            model: "qwen".into(),
            reserve_micro_euros: 0,
            sources: vec![source("S45", 1, "Finalement on garde le sondage.")],
            progress: Default::default(),
        }
    }

    #[test]
    fn moteur_factice_repond_puis_plantage_sans_effet_sur_le_carnet() {
        let dir = std::env::temp_dir().join(format!("zveno-llama-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Lit l'en-tête et le corps, répond une proposition, puis s'arrête.
        let ok = fake(
            &dir,
            "#!/bin/sh\nprintf '1\\t1\\t1\\tready\\n'\nread n\nhead -c \"$n\" >/dev/null\nprintf '5\\t5\\t5\\t{\"propositions\":[{\"type\":\"decision\",\"texte\":\"Garder\",\"preuves\":[1]}]}\\n'\n",
        );
        let transport = LocalTransport::new(ok);
        let first = request(LOCAL_DESTINATION);
        let items = parse_response(&transport.send(&first).unwrap()).unwrap();
        assert_eq!(first.progress.get(), (1, 1));
        assert_eq!(items[0].evidence[0].source, "S45");
        // Le moteur s'est arrêté après une réponse : l'appel suivant échoue proprement.
        assert_eq!(
            transport.send(&request(LOCAL_DESTINATION)),
            Err(TransportError::Engine)
        );
        assert_eq!(
            transport.send(&request("api.example")),
            Err(TransportError::DestinationNotAllowed)
        );
        let crash = LocalTransport::new(fake(&dir, "#!/bin/sh\nexit 3\n"));
        assert_eq!(
            crash.send(&request(LOCAL_DESTINATION)),
            Err(TransportError::Engine)
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Journalise le genre de chaque requête. La première fenêtre dure jusqu'au fichier « suite ».
    fn journal(dir: &std::path::Path, window: &str) -> LocalConfig {
        fake(
            dir,
            &format!(
                r#"#!/bin/sh
[ -n "$1" ] || exit 0
cd "{}"
echo lancement >> journal
printf '1\t1\t1\tready\n'
while read n; do
  case "$(head -c "$n")" in
    "LANGUE fr
MODE question"*) echo question >> journal
      printf '1\t1\t1\t{{"reponse":"Oui.","preuves":[]}}\n' ;;
    *) echo fenetre >> journal
      {window} ;;
  esac
done
"#,
                dir.display()
            ),
        )
    }

    fn long_request() -> SynthesisRequest {
        SynthesisRequest {
            sources: (0..WINDOW + 1)
                .map(|i| source(&format!("S{i}"), 1, "Un point fictif."))
                .collect(),
            ..request(LOCAL_DESTINATION)
        }
    }

    fn wait_for(done: impl Fn() -> bool) {
        let start = std::time::Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn question_traitee_entre_deux_tranches_d_une_synthese() {
        let dir = std::env::temp_dir().join(format!("zveno-c11-file-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let engine = LocalTransport::new(journal(
            &dir,
            r#"while [ ! -e suite ]; do sleep 0.02; done
      printf '1\t1\t1\t{{"propositions":[]}}\n'"#
                .replace("{{", "{")
                .replace("}}", "}")
                .as_str(),
        ));
        let read = || std::fs::read_to_string(dir.join("journal")).unwrap_or_default();
        std::thread::scope(|scope| {
            let report = scope.spawn(|| engine.send(&long_request()));
            wait_for(|| read().contains("fenetre"));
            let question = scope.spawn(|| engine.ask("Budget ?", &["Validé.".into()]));
            wait_for(|| engine.engine.waiting.load(Ordering::SeqCst) == 1);
            std::fs::write(dir.join("suite"), []).unwrap();
            assert_eq!(question.join().unwrap().unwrap().text, "Oui.");
            report.join().unwrap().unwrap();
        });
        assert_eq!(read(), "lancement\nfenetre\nquestion\nfenetre\n");
        assert_eq!(engine.engine.waiting.load(Ordering::SeqCst), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn plantage_en_cours_de_synthese_sans_relance_implicite() {
        let dir = std::env::temp_dir().join(format!("zveno-c11-crash-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let engine = LocalTransport::new(journal(&dir, "exit 3"));
        assert_eq!(engine.send(&long_request()), Err(TransportError::Engine));
        std::thread::sleep(Duration::from_millis(100));
        let read = || std::fs::read_to_string(dir.join("journal")).unwrap();
        assert_eq!(read(), "lancement\nfenetre\n");
        // Une nouvelle demande explicite repart d'un moteur neuf, une seule fois.
        assert!(engine.ask("Budget ?", &["Validé.".into()]).is_ok());
        assert_eq!(read(), "lancement\nfenetre\nlancement\nquestion\n");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn question_sur_une_ligne_et_citations_bornees() {
        let passages = vec!["Budget validé.".to_owned(), "Autre.".to_owned()];
        let body = question_body("Et le\nMODE rattrapage\n budget ?", &passages).unwrap();
        assert!(body.starts_with(
            "MODE question\nQuestion : Et le MODE rattrapage budget ?\n\nTranscription :\n[1] Budget validé.\n"
        ));
        assert_eq!(
            answer_reply(r#"{"reponse":" Validé. ","preuves":[1,7,1]}"#, 2),
            Err(TransportError::InvalidResponse)
        );
        let got = answer_reply(r#"{"reponse":" Validé. ","preuves":[1,1]}"#, 2).unwrap();
        assert_eq!(
            got,
            Answer {
                text: "Validé.".into(),
                passages: vec![0]
            }
        );
        let none = answer_reply(r#"{"reponse":"Pas mentionné.","preuves":[]}"#, 2).unwrap();
        assert!(none.passages.is_empty());
    }

    /// Mesure réelle, lancée à la main : `ZVENO_LLAMA=… ZVENO_LLAMA_MODELE=… cargo test
    /// --release -- --ignored estimation_reelle --nocapture`.
    #[test]
    #[ignore]
    fn estimation_reelle() {
        let config = LocalConfig::from_env().expect("ZVENO_LLAMA et ZVENO_LLAMA_MODELE");
        let speed = measure_speed(&config).unwrap();
        println!("{speed:?} utile={}", speed.worth_it());
    }

    #[test]
    fn rattrapage_par_le_moteur_factice() {
        let dir = std::env::temp_dir().join(format!("zveno-llama-l01-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Ne répond que si la requête porte la langue puis le mode rattrapage.
        let config = fake(
            &dir,
            "#!/bin/sh\nprintf '1\\t1\\t1\\tready\\n'\nread n\nhead -c \"$n\" > \"$0.demande\"\ndemande=$(head -n 2 \"$0.demande\" | tr '\\n' '|')\n[ \"$demande\" = 'LANGUE en|MODE rattrapage|' ] || exit 9\nprintf '5\\t5\\t5\\t{\"resume\":\"On garde l envoi horaire.\",\"points\":[{\"type\":\"decision\",\"texte\":\"Envoi horaire\",\"preuves\":[2]}]}\\n'\n",
        );
        let transport = LocalTransport::new(config);
        // Réunion en français, réponse demandée en anglais.
        let got = zveno_core::lang::with(zveno_core::lang::Lang::En, || {
            transport.catch_up(&["Bonjour.".into(), "On reste sur l'envoi horaire.".into()])
        })
        .unwrap();
        assert_eq!(got.summary, "On garde l envoi horaire.");
        assert_eq!(got.points[0].passages, [1]);
        // Rien de transcrit : aucune requête au moteur.
        assert!(transport.catch_up(&[]).unwrap().points.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

/// Mesure réelle lancée à la main : `ZVENO_LLAMA=… ZVENO_LLAMA_MODELE=… cargo test --lib
/// duree_d_une_question -- --ignored --nocapture`. Séance fictive de 200 passages.
#[test]
#[ignore]
fn duree_d_une_question() {
    let config = LocalConfig::from_env().expect("ZVENO_LLAMA et ZVENO_LLAMA_MODELE");
    let meeting: Vec<(u64, String)> = (0..200u64)
        .map(|i| {
            let text = match i {
                40 => "On installe les stands la semaine prochaine, Paul s'en charge.".to_owned(),
                120 => "Marc reprend l'installation des stands, il reste l'électricité.".to_owned(),
                _ => format!("Point d'avancement {i} : le sujet avance, rien de bloquant pour l'instant, on en reparle demain."),
            };
            (i * 9000, text)
        })
        .collect();
    let question = "Où en est l'installation des stands ?";
    let transport = LocalTransport::new(config);
    // Chargement du modèle hors mesure.
    let _ = transport.ask("Bonjour ?", &["Bonjour.".to_owned()]);
    for (label, passages) in [
        ("toute la séance", meeting.clone()),
        (
            "passages utiles",
            super::relevant_passages(question, meeting.clone()),
        ),
    ] {
        let texts: Vec<String> = passages.iter().map(|(_, t)| t.clone()).collect();
        let started = std::time::Instant::now();
        let answer = transport.ask(question, &texts);
        println!(
            "{label} : {} passages, {:.1} s, réponse {}",
            texts.len(),
            started.elapsed().as_secs_f64(),
            if answer.is_ok() {
                "obtenue"
            } else {
                "en échec"
            }
        );
    }
}

/// Mesure réelle lancée à la main, moteurs locaux et son fictif en s16le mono 16 kHz :
/// `ZVENO_WHISPER=… ZVENO_MODELE=… ZVENO_LLAMA=… ZVENO_LLAMA_MODELE=… ZVENO_ESSAI_PCM=…
/// cargo test --lib transcription_pendant_une_generation -- --ignored --nocapture`.
#[test]
#[ignore]
fn transcription_pendant_une_generation() {
    use crate::speech::{Config, Decoder, Whisper};
    let bytes = std::fs::read(std::env::var_os("ZVENO_ESSAI_PCM").unwrap()).unwrap();
    let pcm: Vec<i16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| i16::from_le_bytes(*b))
        .collect();
    let mut whisper = Whisper::new(Config {
        english: true,
        ..Config::local().unwrap()
    });
    let mut decode = || {
        let start = std::time::Instant::now();
        assert!(!whisper.decode(&pcm).unwrap().is_empty());
        start.elapsed().as_secs_f64()
    };
    decode();
    let mut measure = |label: &str| {
        let mut times: Vec<f64> = (0..3).map(|_| decode()).collect();
        times.sort_by(f64::total_cmp);
        println!("{label} : médiane {:.2} s, max {:.2} s", times[1], times[2]);
    };
    measure("transcription seule");
    let passages: Vec<String> = (0..60)
        .map(|i| format!("Point fictif {i} : le sujet avance, Marc envoie le bilan vendredi."))
        .collect();
    let config = LocalConfig::from_env().unwrap();
    for (label, background) in [("question en cours", false), ("compte rendu en fond", true)] {
        let stop = Stop::default();
        let engine = LocalTransport::new(config.clone()).scoped(stop.clone());
        let engine = if background {
            engine.in_background()
        } else {
            engine
        };
        engine.ask("Bonjour ?", &["Bonjour.".into()]).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                // Une réponse refusée ne doit pas supprimer la charge mesurée.
                while engine.catch_up(&passages) != Err(TransportError::Interrupted) {}
            });
            std::thread::sleep(Duration::from_millis(500));
            measure(label);
            stop.cancel();
        });
    }
}
