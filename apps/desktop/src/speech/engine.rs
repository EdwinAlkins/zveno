//! Protocole local de tools/whisper_bench.cpp. Aucune commande shell, aucun fichier de son.
//! Le chargement et chaque décodage sont surveillés, y compris si un tube cesse de répondre.
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use zveno_core::t;

use crate::inference::{Speed, Stop};
use crate::process::{Engine, Failure, Limits, Priority};

const LIMITS: Limits = Limits {
    timeout: Duration::from_secs(60),
    line: 32_768,
};

#[derive(Clone)]
pub struct Config {
    pub program: PathBuf,
    pub model: PathBuf,
    pub gpu: bool,
    pub english: bool,
}

impl Config {
    /// Le binaire de développement CPU reste utilisable même sans bibliothèque Vulkan.
    pub(crate) fn gpu_program(&self) -> Option<PathBuf> {
        let mut path = self.program.as_os_str().to_owned();
        path.push("-vk");
        let program = PathBuf::from(path);
        program.is_file().then_some(program)
    }

    /// Moteur et modèle par les variables d'environnement, ou à côté de la compilation.
    pub fn local() -> Option<Self> {
        Self::discover(None, None)
    }

    /// Moteur : `ZVENO_WHISPER`, à côté de l'exécutable (paquet), ou dans `target/`.
    /// Modèle : `ZVENO_MODELE`, fichier choisi, modèle téléchargé dans le dossier de
    /// données, ou modèle du banc de développement.
    pub fn discover(data_dir: Option<&Path>, chosen: Option<&Path>) -> Option<Self> {
        use crate::inference::model::{
            TRANSCRIPTION, absolute_file, is_ggml, models_dir, vulkan_requested,
        };
        let exe = std::env::current_exe().ok();
        let target = exe.as_deref().and_then(development_target);
        let program = find_program()?;
        let model = match std::env::var_os("ZVENO_MODELE") {
            Some(path) => absolute_file(PathBuf::from(path)),
            None => chosen
                .map(Path::to_path_buf)
                .and_then(absolute_file)
                .filter(|p| is_ggml(p))
                .into_iter()
                .chain(data_dir.map(|d| models_dir(d).join(TRANSCRIPTION.file)))
                .chain(target.and_then(|_| {
                    Some(
                        PathBuf::from(std::env::var_os("HOME")?)
                            .join(".cache/edwin-granola/p03/modeles")
                            .join(TRANSCRIPTION.file),
                    )
                }))
                .find_map(absolute_file),
        }?;
        Some(Self {
            program,
            model,
            gpu: vulkan_requested(),
            english: false,
        })
    }
}

fn find_program() -> Option<PathBuf> {
    crate::inference::model::installed_engine("ZVENO_WHISPER", "zveno-whisper")
}

/// Moteur `zveno-whisper` présent, même sans modèle.
pub fn program_available() -> bool {
    find_program().is_some()
}

pub fn development_target(exe: &Path) -> Option<&Path> {
    let profile = exe.parent()?;
    let target = profile.parent()?;
    (exe.file_name()? == "zveno"
        && matches!(profile.file_name()?.to_str()?, "debug" | "release")
        && target.file_name()? == "target")
        .then_some(target)
}

#[test]
fn detection_du_moteur_limitee_aux_binaires_du_projet() {
    for profile in ["debug", "release"] {
        let exe = Path::new("/projet/target").join(profile).join("zveno");
        assert_eq!(development_target(&exe), Some(Path::new("/projet/target")));
    }
    assert!(development_target(Path::new("/usr/bin/zveno")).is_none());
    assert!(development_target(Path::new("/projet/target/release/autre")).is_none());
}

pub trait Decoder {
    /// Facultatif, sur le travailleur de parole dès que la voix se confirme.
    fn warm_up(&mut self) {}

    /// Après un échec, le prochain appel repart avec un processus neuf.
    fn decode(&mut self, pcm: &[i16]) -> Result<String, &'static str>;

    fn cpu_fallback(&self) -> bool {
        false
    }
}

pub struct Whisper {
    config: Config,
    process: Option<Result<Engine, &'static str>>,
    cpu_fallback: bool,
}

impl Whisper {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            process: None,
            cpu_fallback: false,
        }
    }
}

impl Decoder for Whisper {
    fn warm_up(&mut self) {
        // Garder aussi l'erreur pour que la reprise reste bornée à une tentative.
        self.process
            .get_or_insert_with(|| start(&self.config).map_err(reason));
    }

    fn decode(&mut self, pcm: &[i16]) -> Result<String, &'static str> {
        if pcm.is_empty() || pcm.len() > 320_000 {
            return Err(t!("Durée audio invalide", "Invalid audio duration"));
        }
        self.warm_up();
        let lang = if self.config.english { "en" } else { "fr" };
        let result = self.process.take().unwrap().and_then(|mut process| {
            let header = format!("{lang} {}\n", pcm.len());
            let samples: Vec<_> = pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
            let text = process
                .exchange(&[header.as_bytes(), &samples], &Stop::default())
                .map_err(reason)?;
            self.process = Some(Ok(process));
            Ok(text)
        });
        if result.is_err() && self.config.gpu {
            // Le découpeur rejoue le même PCM une seule fois, sur CPU cette fois.
            self.config.gpu = false;
            self.cpu_fallback = true;
        }
        result
    }

    fn cpu_fallback(&self) -> bool {
        self.cpu_fallback
    }
}

/// Phrase fictive d'eSpeak NG, 16 kHz mono, 4,1 s, refaite par `tools/voice_pcm.py fr 16000` :
/// « On garde la réunion du mardi jusqu'en mars, et Marc prévient la mairie avant vendredi. »
const SAMPLE: &[u8] = include_bytes!("extrait.pcm");

/// Mesure les deux moteurs sur la même phrase, l'un après l'autre. Le chargement est exclu :
/// en réunion, le moteur reste chargé d'une phrase à l'autre.
pub fn measure_speed(config: &Config) -> Result<Speed, &'static str> {
    let pcm: Vec<i16> = SAMPLE
        .as_chunks()
        .0
        .iter()
        .map(|b| i16::from_le_bytes(*b))
        .collect();
    let timed = |gpu| {
        let mut whisper = Whisper::new(Config {
            gpu,
            english: false,
            ..config.clone()
        });
        whisper.warm_up();
        let start = Instant::now();
        whisper.decode(&pcm)?;
        Ok::<_, &'static str>(start.elapsed())
    };
    // La carte d'abord : si elle est inutilisable, inutile d'attendre le processeur.
    let gpu = timed(true)?;
    Ok(Speed {
        cpu: timed(false)?,
        gpu,
    })
}

fn start(config: &Config) -> Result<Engine, Failure> {
    let gpu_program = config.gpu.then(|| config.gpu_program()).flatten();
    let mut command = Command::new(gpu_program.as_ref().unwrap_or(&config.program));
    command.arg(&config.model).arg("--zveno");
    if config.gpu {
        command.arg("--gpu");
    }
    Engine::start(command, Priority::Live, LIMITS, &Stop::default())
}

fn reason(failure: Failure) -> &'static str {
    match failure {
        Failure::Launch => t!("Moteur local indisponible", "Local engine unavailable"),
        Failure::NotReady => t!("Modèle local indisponible", "Local model unavailable"),
        Failure::Exited | Failure::Cancelled => {
            t!("Moteur local interrompu", "Local engine interrupted")
        }
        Failure::Timeout => t!("Délai du moteur local dépassé", "Local engine timed out"),
        Failure::Protocol => t!("Réponse locale invalide", "Invalid local response"),
    }
}
