//! S05 · Moteur et modèle de la synthèse locale, sans variable d'environnement.
//!
//! Le moteur (`carnet-llama`) est livré avec le carnet : à côté de l'exécutable dans le
//! paquet (`/usr/lib/zveno`), ou dans `target/` en développement. Le modèle est
//! cherché dans l'ordre : `CARNET_LLAMA_MODELE`, fichier choisi dans les réglages, modèle
//! téléchargé dans le dossier de données, puis celui d'une autre application connue
//! (Meetily). S'il manque, le carnet le télécharge **sur demande** depuis une adresse et une
//! empreinte figées, avec reprise après coupure.
use carnet_core::{t, tf};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

/// Modèle téléchargeable, figé par révision, taille et empreinte.
#[derive(Clone, Copy, Debug)]
pub struct ModelSpec {
    pub name: &'static str,
    pub file: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    pub size: u64,
    pub license: &'static str,
}

/// Modèle retenu pour la synthèse locale (relais S05) : Qwen3.5 4B, quantification Q4_K_M,
/// publié par Unsloth à partir de Qwen/Qwen3.5-4B. Même fichier que celui mesuré.
pub const SYNTHESIS: ModelSpec = ModelSpec {
    name: "Qwen3.5 4B",
    file: "Qwen3.5-4B-Q4_K_M.gguf",
    url: "https://huggingface.co/unsloth/Qwen3.5-4B-GGUF/resolve/e87f176479d0855a907a41277aca2f8ee7a09523/Qwen3.5-4B-Q4_K_M.gguf",
    sha256: "00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4",
    size: 2_740_937_888,
    license: "Apache-2.0",
};

/// Modèle de transcription retenu (T01, T02) : Whisper large-v3-turbo, quantification q5_0,
/// publié avec whisper.cpp. Même fichier et même empreinte que ceux mesurés.
pub const TRANSCRIPTION: ModelSpec = ModelSpec {
    name: "Whisper large-v3-turbo",
    file: "ggml-large-v3-turbo-q5_0.bin",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo-q5_0.bin",
    sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
    size: 574_041_195,
    license: "MIT",
};

/// Clé de préférence : modèle de transcription choisi par l'utilisateur.
pub const SPEECH_CHOSEN_KEY: &str = "transcription.modele";

/// Modèle Whisper au format ggml : les quatre premiers octets valent « lmgg ».
pub fn is_ggml(path: &Path) -> bool {
    let mut magic = [0u8; 4];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut magic))
        .is_ok()
        && &magic == b"lmgg"
}

/// Clé de préférence : chemin d'un modèle choisi par l'utilisateur.
pub const CHOSEN_KEY: &str = "synthese.modele";

/// D'où vient le modèle utilisé, pour l'afficher.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    Environment,
    Chosen,
    Downloaded,
    /// Trouvé dans le dossier d'une autre application.
    Found(&'static str),
}

impl Origin {
    pub fn label(&self) -> String {
        match self {
            Origin::Environment => t!(
                "imposé par CARNET_LLAMA_MODELE",
                "set by CARNET_LLAMA_MODELE"
            )
            .into(),
            Origin::Chosen => t!("choisi dans les réglages", "chosen in the settings").into(),
            Origin::Downloaded => t!("téléchargé par Zveno", "downloaded by Zveno").into(),
            Origin::Found(app) => tf!(
                "trouvé dans le dossier de {app}",
                "found in the {app} folder"
            ),
        }
    }
}

pub fn models_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("modeles")
}

/// Fichier GGUF : les quatre premiers octets valent « GGUF ».
pub fn is_gguf(path: &Path) -> bool {
    let mut magic = [0u8; 4];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut magic))
        .is_ok()
        && &magic == b"GGUF"
}

pub(crate) fn absolute_file(path: PathBuf) -> Option<PathBuf> {
    (path.is_absolute() && path.is_file()).then_some(path)
}

/// Moteur de synthèse : `CARNET_LLAMA`, à côté de l'exécutable (paquet), ou dans `target/`.
pub fn find_program() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("CARNET_LLAMA") {
        return absolute_file(PathBuf::from(path));
    }
    let exe = std::env::current_exe().ok()?;
    let beside = exe.parent().map(|dir| dir.join("carnet-llama"));
    let target = crate::speech::development_target(&exe).map(|dir| dir.join("carnet-llama"));
    beside.into_iter().chain(target).find_map(absolute_file)
}

/// Emplacements d'autres applications qui livrent le même modèle.
fn elsewhere() -> Vec<(&'static str, PathBuf)> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Vec::new();
    };
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/share"));
    vec![(
        "Meetily",
        data.join("com.meetily.ai/models/summary")
            .join(SYNTHESIS.file),
    )]
}

/// Modèle à utiliser, avec son origine.
pub fn find_model(data_dir: &Path, chosen: Option<&Path>) -> Option<(PathBuf, Origin)> {
    if let Some(path) = std::env::var_os("CARNET_LLAMA_MODELE") {
        return absolute_file(PathBuf::from(path)).map(|p| (p, Origin::Environment));
    }
    if let Some(path) = chosen.map(Path::to_path_buf).and_then(absolute_file)
        && is_gguf(&path)
    {
        return Some((path, Origin::Chosen));
    }
    let downloaded = models_dir(data_dir).join(SYNTHESIS.file);
    if downloaded.is_file() {
        return Some((downloaded, Origin::Downloaded));
    }
    elsewhere()
        .into_iter()
        .find(|(_, path)| path.is_file() && is_gguf(path))
        .map(|(app, path)| (path, Origin::Found(app)))
}

/// Place libre sur le disque qui contient `dir`, en octets.
fn free_space(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt as _;
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: chemin terminé par un zéro, structure initialisée et possédée ici.
    (unsafe { libc::statvfs(c.as_ptr(), &mut stat) } == 0)
        .then(|| stat.f_bavail as u64 * stat.f_frsize as u64)
}

/// Phase d'un téléchargement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Downloading,
    Verifying,
}

/// Téléchargement en arrière-plan, annulable. Le fichier partiel est gardé pour reprendre.
pub struct Download {
    pub spec: ModelSpec,
    done: Arc<AtomicU64>,
    phase: Arc<AtomicU8>,
    cancel: Arc<AtomicBool>,
    result: Receiver<Result<PathBuf, String>>,
}

impl Download {
    pub fn start(spec: ModelSpec, data_dir: &Path, notify: impl Fn() + Send + 'static) -> Self {
        let done = Arc::new(AtomicU64::new(0));
        let phase = Arc::new(AtomicU8::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (send, result) = channel();
        let dir = models_dir(data_dir);
        {
            let (done, phase, cancel) = (done.clone(), phase.clone(), cancel.clone());
            let spawned = std::thread::Builder::new()
                .name("modele".into())
                .spawn(move || {
                    crate::process::yield_cpu();
                    let start = std::time::Instant::now();
                    crate::log::info("modele.telechargement", &[("taille", spec.size.into())]);
                    let outcome = fetch(&spec, &dir, &done, &phase, &cancel, &notify, &request);
                    crate::log::write(
                        match &outcome {
                            Err(_) if !cancel.load(Ordering::SeqCst) => crate::log::Level::Error,
                            _ => crate::log::Level::Info,
                        },
                        "modele.telechargement_fini",
                        &[
                            ("reussi", outcome.is_ok().into()),
                            ("annule", cancel.load(Ordering::SeqCst).into()),
                            ("verification", (phase.load(Ordering::Relaxed) == 1).into()),
                            ("octets", done.load(Ordering::Relaxed).into()),
                            ("duree", start.elapsed().into()),
                        ],
                    );
                    let _ = send.send(outcome);
                    notify();
                });
            if spawned.is_err() {
                // Canal fermé : `poll` le signalera.
            }
        }
        Self {
            spec,
            done,
            phase,
            cancel,
            result,
        }
    }

    /// Octets reçus et taille attendue.
    pub fn progress(&self) -> (u64, u64) {
        (self.done.load(Ordering::Relaxed), self.spec.size)
    }

    pub fn phase(&self) -> Phase {
        if self.phase.load(Ordering::Relaxed) == 1 {
            Phase::Verifying
        } else {
            Phase::Downloading
        }
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    /// Résultat, une fois terminé.
    pub fn poll(&self) -> Option<Result<PathBuf, String>> {
        match self.result.try_recv() {
            Ok(r) => Some(r),
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            Err(_) => Some(Err(t!(
                "Téléchargement interrompu.",
                "Download interrupted."
            )
            .into())),
        }
    }
}

/// Réponse du serveur, réduite à ce qui décide de l'écriture.
struct Reply {
    status: u16,
    range: Option<String>,
    length: Option<u64>,
    body: Box<dyn Read>,
}

/// La suite demandée, exactement, d'un fichier de la taille attendue.
fn continues(range: Option<&str>, have: u64, size: u64) -> bool {
    range.is_some_and(|r| r.trim() == format!("bytes {have}-{}/{size}", size - 1))
}

/// Fichier partiel ordinaire et déjà présent. Un lien ou un dossier n'est ni suivi ni modifié.
fn partial(part: &Path) -> Result<u64, String> {
    match std::fs::symlink_metadata(part) {
        Ok(meta) if meta.is_file() => Ok(meta.len()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
        _ => Err(t!(
            "Fichier partiel inattendu dans le dossier des modèles.",
            "Unexpected partial file in the models folder."
        )
        .into()),
    }
}

fn request(url: &str, from: u64) -> Result<Reply, String> {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    let tls = TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .root_certs(RootCerts::WebPki)
        .build();
    let config = ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        // Hugging Face renvoie vers son réseau de diffusion.
        .max_redirects(5)
        .http_status_as_error(false)
        .proxy(None)
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .build();
    let agent = ureq::Agent::new_with_config(config);
    let mut request = agent.get(url);
    if from > 0 {
        request = request.header("Range", &format!("bytes={from}-"));
    }
    let response = request.call().map_err(|_| {
        t!(
            "Hugging Face injoignable. Vérifiez la connexion puis réessayez.",
            "Hugging Face is unreachable. Check your connection and try again."
        )
        .to_owned()
    })?;
    let header = |name: &str| {
        let value = response.headers().get(name)?.to_str().ok()?;
        Some(value.to_owned())
    };
    Ok(Reply {
        status: response.status().as_u16(),
        range: header("content-range"),
        length: header("content-length").and_then(|v| v.parse().ok()),
        body: Box::new(response.into_body().into_reader()),
    })
}

fn fetch(
    spec: &ModelSpec,
    dir: &Path,
    done: &AtomicU64,
    phase: &AtomicU8,
    cancel: &AtomicBool,
    notify: &dyn Fn(),
    get: &dyn Fn(&str, u64) -> Result<Reply, String>,
) -> Result<PathBuf, String> {
    use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|_| {
            t!(
                "Dossier des modèles impossible à créer.",
                "Could not create the models folder."
            )
            .to_owned()
        })?;
    let target = dir.join(spec.file);
    let part = dir.join(format!(".{}.part", spec.file));
    let mut have = partial(&part)?;
    if have > spec.size {
        let _ = std::fs::remove_file(&part);
        have = 0;
    }
    let missing = spec.size - have;
    if free_space(dir).is_some_and(|free| free < missing + 256 * 1024 * 1024) {
        return Err(tf!(
            "Place insuffisante : il faut {} de libre.",
            "Not enough space: {} must be free.",
            human(missing + 256 * 1024 * 1024)
        ));
    }
    done.store(have, Ordering::Relaxed);
    if have < spec.size {
        let mut reply = get(spec.url, have)?;
        // Suite incohérente ou refusée : reprendre du début, une seule fois.
        if have > 0
            && (reply.status == 416
                || reply.status == 206 && !continues(reply.range.as_deref(), have, spec.size))
        {
            have = 0;
            reply = get(spec.url, 0)?;
        }
        let (append, expected) = match reply.status {
            206 if have > 0 => (true, spec.size - have),
            200 => (false, spec.size),
            206 => {
                return Err(t!(
                    "Réponse incohérente du serveur. Réessayez plus tard.",
                    "Inconsistent response from the server. Try again later."
                )
                .into());
            }
            status => {
                return Err(tf!(
                    "Téléchargement refusé (HTTP {status}).",
                    "Download refused (HTTP {status})."
                ));
            }
        };
        // Avant d'ouvrir le fichier : une page d'erreur ne doit pas effacer ce qui est reçu.
        if reply.length.is_some_and(|n| n != expected) {
            return Err(t!(
                "Taille inattendue : le fichier du serveur n'est pas celui attendu.",
                "Unexpected size: this is not the expected file."
            )
            .into());
        }
        done.store(if append { have } else { 0 }, Ordering::Relaxed);
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(append)
            .truncate(!append)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&part)
            .map_err(|_| {
                t!(
                    "Écriture du modèle impossible.",
                    "Could not write the model."
                )
                .to_owned()
            })?;
        let mut body = reply.body.take(expected + 1);
        let mut buffer = vec![0u8; 1 << 20];
        let mut last_notice = std::time::Instant::now();
        loop {
            if cancel.load(Ordering::SeqCst) {
                return Err(t!(
                    "Téléchargement mis en pause. Il reprendra où il s'est arrêté.",
                    "Download paused. It will resume where it stopped."
                )
                .into());
            }
            let n = body.read(&mut buffer).map_err(|_| {
                t!(
                    "Connexion coupée. Réessayez : le téléchargement reprendra.",
                    "Connection lost. Try again: the download will resume."
                )
                .to_owned()
            })?;
            if n == 0 {
                break;
            }
            file.write_all(&buffer[..n]).map_err(|_| {
                t!(
                    "Écriture du modèle impossible (disque plein ?).",
                    "Could not write the model (disk full?)."
                )
                .to_owned()
            })?;
            let total = done.fetch_add(n as u64, Ordering::Relaxed) + n as u64;
            if total > spec.size {
                let _ = std::fs::remove_file(&part);
                return Err(t!(
                    "Fichier plus grand qu'attendu : téléchargement abandonné.",
                    "File larger than expected: download abandoned."
                )
                .into());
            }
            if last_notice.elapsed() > Duration::from_millis(250) {
                last_notice = std::time::Instant::now();
                notify();
            }
        }
        file.sync_all().map_err(|_| {
            t!(
                "Écriture du modèle impossible.",
                "Could not write the model."
            )
            .to_owned()
        })?;
    }
    phase.store(1, Ordering::Relaxed);
    notify();
    if std::fs::metadata(&part).map_or(0, |m| m.len()) != spec.size {
        return Err(t!(
            "Téléchargement incomplet. Réessayez : il reprendra où il s'est arrêté.",
            "Download incomplete. Try again: it will resume where it stopped."
        )
        .into());
    }
    if sha256_hex(&part).as_deref() != Some(spec.sha256) {
        let _ = std::fs::remove_file(&part);
        return Err(t!(
            "Empreinte du fichier inattendue : fichier supprimé, téléchargement à refaire.",
            "Unexpected file checksum: file deleted, please download it again."
        )
        .into());
    }
    std::fs::rename(&part, &target).map_err(|_| {
        t!(
            "Installation du modèle impossible.",
            "Could not install the model."
        )
        .to_owned()
    })?;
    Ok(target)
}

fn sha256_hex(path: &Path) -> Option<String> {
    use sha2::Digest as _;
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = sha2::Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buffer).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Some(
        hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

/// « 2,7 Go », « 512 Mo ».
pub fn human(bytes: u64) -> String {
    let gb = bytes as f64 / 1e9;
    if gb >= 1. {
        tf!("{gb:.1} Go", "{gb:.1} GB").replace('.', ",")
    } else {
        tf!("{} Mo", "{} MB", (bytes as f64 / 1e6).round() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modele_retenu_fige() {
        assert!(SYNTHESIS.url.starts_with("https://huggingface.co/"));
        assert!(SYNTHESIS.url.ends_with(SYNTHESIS.file));
        // Révision figée, jamais « main ».
        assert!(!SYNTHESIS.url.contains("/resolve/main/"));
        assert_eq!(SYNTHESIS.sha256.len(), 64);
        assert_eq!(human(SYNTHESIS.size), "2,7 Go");
        assert_eq!(human(256 * 1024 * 1024), "268 Mo");
    }

    #[test]
    fn modele_choisi_seulement_si_gguf() {
        let dir = std::env::temp_dir().join(format!("carnet-s05-modele-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(models_dir(&dir)).unwrap();
        let fake = dir.join("faux.gguf");
        std::fs::write(&fake, b"pas un modele").unwrap();
        let real = dir.join("vrai.gguf");
        std::fs::write(&real, b"GGUF\x03\x00\x00\x00").unwrap();
        assert!(!is_gguf(&fake) && is_gguf(&real));
        // Sans variable d'environnement, le choix de l'utilisateur passe en premier.
        if std::env::var_os("CARNET_LLAMA_MODELE").is_none() {
            assert_eq!(
                find_model(&dir, Some(&real)),
                Some((real.clone(), Origin::Chosen))
            );
            let installed = models_dir(&dir).join(SYNTHESIS.file);
            std::fs::write(&installed, b"GGUF").unwrap();
            assert_eq!(
                find_model(&dir, Some(&fake)),
                Some((installed, Origin::Downloaded))
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Essai réel, lancé à la main : `CARNET_ESSAI_PARTIEL=/dossier` contenant un fichier
    /// partiel `.Qwen3.5-4B-Q4_K_M.gguf.part` (copie tronquée du vrai modèle). Ne télécharge
    /// que la fin, par la vraie adresse, puis vérifie l'empreinte.
    #[test]
    #[ignore]
    fn reprise_reelle_du_telechargement() {
        let dir = PathBuf::from(std::env::var_os("CARNET_ESSAI_PARTIEL").unwrap());
        // CARNET_ESSAI_MODELE=transcription pour le modèle Whisper.
        let spec = match std::env::var("CARNET_ESSAI_MODELE").as_deref() {
            Ok("transcription") => TRANSCRIPTION,
            _ => SYNTHESIS,
        };
        let before = std::fs::metadata(models_dir(&dir).join(format!(".{}.part", spec.file)))
            .unwrap()
            .len();
        let download = Download::start(spec, &dir, || {});
        let started = std::time::Instant::now();
        let result = loop {
            if let Some(r) = download.poll() {
                break r;
            }
            std::thread::sleep(Duration::from_millis(200));
        };
        let path = result.unwrap();
        println!(
            "repris à {before} octets, {} reçus en {:?}",
            spec.size - before,
            started.elapsed()
        );
        assert_eq!(std::fs::metadata(&path).unwrap().len(), spec.size);
    }

    #[test]
    fn empreinte_sha256() {
        let path = std::env::temp_dir().join(format!("carnet-s05-sha-{}", std::process::id()));
        std::fs::write(&path, b"abc").unwrap();
        assert_eq!(
            sha256_hex(&path).as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        let _ = std::fs::remove_file(&path);
    }

    /// Serveur fictif : `corps` est le fichier que chaque adresse rendrait.
    #[test]
    fn reprise_refusee_si_la_reponse_ne_suit_pas() {
        use std::cell::RefCell;
        const DATA: &[u8] = b"GGUF modele fictif";
        let size = DATA.len() as u64;
        let dir = std::env::temp_dir().join(format!("zveno-c15-modele-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sum = {
            let file = dir.join("reference");
            std::fs::write(&file, DATA).unwrap();
            sha256_hex(&file).unwrap()
        };
        let spec = ModelSpec {
            file: "fictif.gguf",
            url: "https://exemple.invalid/fictif.gguf",
            size,
            sha256: sum.leak(),
            ..SYNTHESIS
        };
        let part = dir.join(".fictif.gguf.part");
        let target = dir.join("fictif.gguf");
        let reply = |status, range: Option<String>, body: &[u8]| Reply {
            status,
            range,
            length: Some(body.len() as u64),
            body: Box::new(std::io::Cursor::new(body.to_vec())),
        };
        let run = |start: &[u8], first: &dyn Fn(usize) -> Reply| {
            let _ = std::fs::remove_file(&target);
            std::fs::write(&part, start).unwrap();
            let asked = RefCell::new(Vec::new());
            let result = fetch(
                &spec,
                &dir,
                &AtomicU64::new(0),
                &AtomicU8::new(0),
                &AtomicBool::new(false),
                &|| {},
                &|_, from| {
                    asked.borrow_mut().push(from);
                    Ok(if from == 0 {
                        reply(200, None, DATA)
                    } else {
                        first(from as usize)
                    })
                },
            );
            (result.is_ok(), asked.into_inner())
        };
        let last = size - 1;
        let good = |from: usize| {
            reply(
                206,
                Some(format!("bytes {from}-{last}/{size}")),
                &DATA[from..],
            )
        };
        assert_eq!(run(&DATA[..5], &good), (true, vec![5]));
        // Autre position, autre taille, plage absente ou refusée : tout est repris du début.
        let elsewhere = |_| reply(206, Some(format!("bytes 0-{last}/{size}")), DATA);
        let other =
            |from: usize| reply(206, Some(format!("bytes {from}-{last}/999")), &DATA[from..]);
        let absent = |from: usize| reply(206, None, &DATA[from..]);
        let refused = |_| reply(416, None, b"");
        let bad: [&dyn Fn(usize) -> Reply; 4] = [&elsewhere, &other, &absent, &refused];
        for case in bad {
            assert_eq!(run(&DATA[..5], case), (true, vec![5, 0]));
        }
        assert_eq!(std::fs::read(&target).unwrap(), DATA);
        // Une page d'erreur en 200 n'efface pas ce qui est déjà reçu.
        assert_eq!(
            run(&DATA[..5], &|_| reply(200, None, b"erreur")),
            (false, vec![5])
        );
        assert_eq!(std::fs::read(&part).unwrap(), &DATA[..5]);
        // Bonne taille, contenu différent : rien n'est installé, le partiel est retiré.
        assert_eq!(run(b"XXXXX", &good), (false, vec![5]));
        assert!(!target.exists() && !part.exists());
        // Un lien à la place du fichier partiel n'est ni suivi ni remplacé.
        let victim = dir.join("reference");
        std::os::unix::fs::symlink(&victim, &part).unwrap();
        let none = |_: &str, _| -> Result<Reply, String> { panic!("aucune requête") };
        let result = fetch(
            &spec,
            &dir,
            &AtomicU64::new(0),
            &AtomicU8::new(0),
            &AtomicBool::new(false),
            &|| {},
            &none,
        );
        assert!(result.is_err() && part.is_symlink());
        assert_eq!(std::fs::read(&victim).unwrap(), DATA);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
