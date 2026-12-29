//! C11 · Processus enfants du carnet : un seul lancement, un seul protocole de moteur.
//!
//! Un enfant ne survit jamais au carnet, même tué par SIGKILL en plein calcul. Chaque échange
//! a une échéance et un signal d'arrêt. Aucune relance ici : l'appelant décide.
use crate::log;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

use crate::inference::Stop;

/// Partage du processeur quand capture, transcription et génération tournent ensemble.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Priority {
    /// Capture et transcription : priorité du carnet.
    Live,
    /// Génération et téléchargement : cèdent le processeur aux précédents.
    Background,
}

const BACKGROUND_NICE: libc::c_int = 10;

/// Échanges de transcription en cours. La priorité du processeur ne suffit pas : les deux
/// moteurs se disputent aussi la mémoire (mesure du relais C11).
static LIVE: AtomicUsize = AtomicUsize::new(0);

struct LiveGuard;

impl LiveGuard {
    fn new() -> Self {
        LIVE.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for LiveGuard {
    fn drop(&mut self) {
        LIVE.fetch_sub(1, Ordering::SeqCst);
    }
}

type Launch = (Command, mpsc::SyncSender<std::io::Result<Child>>);

/// Lance un enfant que le noyau tue à la mort du carnet.
///
/// Linux envoie ce signal à la fin du *thread* qui a lancé l'enfant, pas du processus. Tous
/// les lancements passent donc par un thread qui dure autant que le carnet : sinon un moteur
/// gardé entre deux demandes mourrait avec le travailleur qui l'a démarré.
pub(crate) fn spawn(mut command: Command, priority: Priority) -> std::io::Result<Child> {
    static LAUNCHER: OnceLock<Option<Mutex<mpsc::Sender<Launch>>>> = OnceLock::new();
    let parent = std::process::id() as libc::pid_t;
    // SAFETY: entre fork et exec, seulement des appels système sûrs après fork, sans
    // allocation ni verrou. `last_os_error` et `ErrorKind` n'allouent pas.
    unsafe {
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            // Le carnet a pu mourir juste avant l'appel précédent.
            if libc::getppid() != parent {
                return Err(std::io::ErrorKind::BrokenPipe.into());
            }
            if priority == Priority::Background {
                yield_cpu();
            }
            Ok(())
        });
    }
    let launcher = LAUNCHER.get_or_init(|| {
        let (send, receive) = mpsc::channel::<Launch>();
        std::thread::Builder::new()
            .name("processus".into())
            .spawn(move || {
                for (mut command, reply) in receive {
                    let _ = reply.send(command.spawn());
                }
            })
            .ok()
            .map(|_| Mutex::new(send))
    });
    let closed = || std::io::Error::from(std::io::ErrorKind::BrokenPipe);
    let (send, receive) = mpsc::sync_channel(1);
    crate::sync::lock(launcher.as_ref().ok_or_else(closed)?)
        .send((command, send))
        .map_err(|_| closed())?;
    receive.recv().map_err(|_| closed())?
}

/// Les moteurs livrés demandent AVX2, FMA, F16C et BMI2 (`tools/moteurs.sh`). Sans eux, ils
/// s'arrêteraient sur une instruction inconnue.
pub(crate) fn engines_supported() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        is_x86_feature_detected!("avx2")
            && is_x86_feature_detected!("fma")
            && is_x86_feature_detected!("f16c")
            && is_x86_feature_detected!("bmi2")
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        true
    }
}

/// Baisse la priorité du thread appelant et de ceux qu'il créera. Un refus est sans gravité.
pub(crate) fn yield_cpu() {
    // SAFETY: appel système sans pointeur. Sous Linux, 0 désigne le thread appelant.
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, BACKGROUND_NICE);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    /// Programme absent ou lancement refusé.
    Launch,
    /// Moteur lancé, modèle non chargé.
    NotReady,
    /// Tube fermé : le moteur s'est arrêté.
    Exited,
    /// Échéance dépassée, moteur tué.
    Timeout,
    /// Arrêt demandé, moteur tué.
    Cancelled,
    /// Ligne hors protocole.
    Protocol,
}

/// Bornes d'un échange, chargement du modèle compris.
#[derive(Clone, Copy)]
pub(crate) struct Limits {
    pub timeout: Duration,
    pub line: u64,
}

/// Moteur C++ piloté par tubes (`tools/whisper_bench.cpp`, `tools/zveno_llama.cpp`) :
/// une requête, puis une ligne « a⇥b⇥c⇥texte » où a, b et c sont des durées.
pub(crate) struct Engine {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    limits: Limits,
    priority: Priority,
}

impl Engine {
    pub fn start(
        mut command: Command,
        priority: Priority,
        limits: Limits,
        stop: &Stop,
    ) -> Result<Self, Failure> {
        if stop.cancelled() {
            return Err(Failure::Cancelled);
        }
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let name = priority.engine();
        let gpu = command.get_args().any(|a| a == "--gpu");
        let start = Instant::now();
        let mut child = spawn(command, priority).map_err(|_| {
            log::error("moteur.lancement_refuse", &[("moteur", name.into())]);
            Failure::Launch
        })?;
        if let Some(stderr) = child.stderr.take() {
            listen(stderr, name);
        }
        let mut engine = Self {
            input: child.stdin.take().unwrap(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
            limits,
            priority,
        };
        let ready = match engine.exchange(&[], stop)?.as_str() {
            "ready" => Ok(engine),
            _ => Err(Failure::NotReady),
        };
        let fields = [
            ("moteur", name.into()),
            ("gpu", gpu.into()),
            ("pret", ready.is_ok().into()),
            ("duree", start.elapsed().into()),
        ];
        let level = if ready.is_ok() {
            log::Level::Info
        } else {
            log::Level::Error
        };
        log::write(level, "moteur.demarrage", &fields);
        ready
    }

    /// Écrit les morceaux de la requête et attend une ligne. Après un échec, jeter le moteur.
    pub fn exchange(&mut self, request: &[&[u8]], stop: &Stop) -> Result<String, Failure> {
        self.exchange_yielding(request, stop, &|| false)
    }

    /// Comme `exchange`, mais suspend le moteur pendant chaque décodage de la parole tant que
    /// `yields` l'accepte. Le temps suspendu ne compte pas dans l'échéance.
    pub fn exchange_yielding(
        &mut self,
        request: &[&[u8]],
        stop: &Stop,
        yields: &dyn Fn() -> bool,
    ) -> Result<String, Failure> {
        let start = Instant::now();
        let result = self.exchange_with(request, stop, yields);
        let name = ("moteur", self.priority.engine().into());
        let took = ("duree", start.elapsed().into());
        match &result {
            Ok(_) => log::debug("moteur.reponse", &[name, took]),
            Err(Failure::Cancelled) => log::debug("moteur.annule", &[name, took]),
            Err(failure) => {
                let (code, signal) = self.ending();
                log::error(
                    "moteur.echec",
                    &[
                        name,
                        took,
                        ("cause", failure.code().into()),
                        ("sortie", code.into()),
                        ("signal", signal.into()),
                    ],
                );
            }
        }
        result
    }

    /// Code de sortie et signal d'un moteur arrêté, -1 si inconnus. Le signal 9 sans demande
    /// de notre part trahit souvent un manque de mémoire.
    fn ending(&mut self) -> (i32, i32) {
        use std::os::unix::process::ExitStatusExt;
        for _ in 0..10 {
            if let Ok(Some(status)) = self.child.try_wait() {
                return (status.code().unwrap_or(-1), status.signal().unwrap_or(-1));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        (-1, -1)
    }

    fn exchange_with(
        &mut self,
        request: &[&[u8]],
        stop: &Stop,
        yields: &dyn Fn() -> bool,
    ) -> Result<String, Failure> {
        if stop.cancelled() {
            return Err(Failure::Cancelled);
        }
        let _live = (self.priority == Priority::Live).then(LiveGuard::new);
        let (send, receive) = mpsc::sync_channel(1);
        let Self {
            child,
            input,
            output,
            limits,
            priority: _,
        } = self;
        let limits = *limits;
        std::thread::scope(|scope| {
            scope.spawn(move || {
                let mut io = || -> std::io::Result<String> {
                    for part in request {
                        input.write_all(part)?;
                    }
                    input.flush()?;
                    let mut line = String::new();
                    output.take(limits.line).read_line(&mut line)?;
                    Ok(line)
                };
                let _ = send.send(io());
            });
            let mut last = Instant::now();
            let mut active = Duration::ZERO;
            let mut paused = false;
            let received = loop {
                let now = Instant::now();
                if !paused {
                    active += now - last;
                }
                last = now;
                let failure = if stop.cancelled() {
                    Some(Failure::Cancelled)
                } else if active >= limits.timeout {
                    Some(Failure::Timeout)
                } else {
                    None
                };
                if let Some(failure) = failure {
                    // Ferme les tubes : le lecteur se termine et la portée peut rendre la main.
                    let _ = child.kill();
                    return Err(failure);
                }
                let pause = LIVE.load(Ordering::SeqCst) != 0 && yields();
                if pause != paused {
                    signal(child, if pause { libc::SIGSTOP } else { libc::SIGCONT });
                    paused = pause;
                }
                match receive.recv_timeout(Duration::from_millis(25)) {
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    result => break result,
                }
            };
            if paused {
                signal(child, libc::SIGCONT);
            }
            if stop.cancelled() {
                return Err(Failure::Cancelled);
            }
            match received {
                Ok(Ok(line)) if line.ends_with('\n') => {
                    let mut fields = line.splitn(4, '\t');
                    for _ in 0..3 {
                        fields
                            .next()
                            .and_then(|v| v.parse::<u64>().ok())
                            .ok_or(Failure::Protocol)?;
                    }
                    Ok(fields.next().ok_or(Failure::Protocol)?.trim().to_owned())
                }
                _ => Err(Failure::Exited),
            }
        })
    }

    #[cfg(test)]
    pub fn id(&self) -> u32 {
        self.child.id()
    }
}

impl Failure {
    fn code(self) -> &'static str {
        match self {
            Self::Launch => "lancement",
            Self::NotReady => "modele_non_charge",
            Self::Exited => "arret",
            Self::Timeout => "delai_depasse",
            Self::Cancelled => "annule",
            Self::Protocol => "reponse_invalide",
        }
    }
}

impl Priority {
    fn engine(self) -> &'static str {
        match self {
            Self::Live => "whisper",
            Self::Background => "llama",
        }
    }
}

/// Traduit une ligne d'erreur du moteur en code fixe. La ligne n'est jamais recopiée : elle
/// peut citer un chemin ou un texte.
fn complaint(line: &str) -> Option<&'static str> {
    let line = line.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| line.contains(w));
    Some(
        if has(&[
            "out of memory",
            "outofdevicememory",
            "outofhostmemory",
            "bad_alloc",
        ]) || has(&["failed to allocate", "unable to allocate"])
        {
            "memoire_insuffisante"
        } else if has(&["device lost", "devicelost"]) {
            "carte_graphique_perdue"
        } else if has(&[
            "failed to load",
            "unable to load",
            "failed to open",
            "invalid model",
        ]) {
            "modele_illisible"
        } else if has(&["no gpu found", "no devices found", "no usable gpu"]) {
            "carte_graphique_absente"
        } else if has(&["context size", "exceeds the", "too many tokens"]) {
            "contexte_depasse"
        } else if has(&["assert", "abort"]) && !has(&["set_abort_callback"]) {
            // llama.cpp écrit « set_abort_callback: call » à chaque démarrage normal.
            "assertion"
        } else if has(&["error", "failed"]) {
            "autre_erreur"
        } else {
            return None;
        },
    )
}

/// Vide la sortie d'erreur du moteur, sans quoi il se bloquerait. Chaque code une seule fois.
fn listen(stderr: std::process::ChildStderr, engine: &'static str) {
    let _ = std::thread::Builder::new()
        .name("moteur-messages".into())
        .spawn(move || {
            let mut reader = BufReader::new(stderr);
            let mut seen = std::collections::BTreeSet::new();
            let mut line = Vec::new();
            // Une ligne sans fin est lue par morceaux, sans grossir en mémoire.
            while matches!(
                (&mut reader).take(4096).read_until(b'\n', &mut line),
                Ok(1..)
            ) {
                if let Some(code) = complaint(&String::from_utf8_lossy(&line))
                    && seen.insert(code)
                {
                    log::warn(
                        "moteur.message",
                        &[("moteur", engine.into()), ("code", code.into())],
                    );
                }
                line.clear();
            }
        });
}

fn signal(child: &Child, signal: libc::c_int) {
    // SAFETY: enfant pas encore attendu, son numéro ne peut pas avoir été réattribué.
    unsafe {
        libc::kill(child.id() as libc::pid_t, signal);
    }
}

/// Enfant tué puis attendu quand son propriétaire disparaît.
pub(crate) struct Owned(pub Child);

impl Drop for Owned {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    const LIMITS: Limits = Limits {
        timeout: Duration::from_secs(5),
        line: 1024,
    };

    fn shell(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        command
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("zveno-c11-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn wait_for(what: &str, limit: Duration, done: impl Fn() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < limit, "délai dépassé : {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Champs de /proc/PID/stat après le nom : état, parent… Absent si le processus a disparu.
    fn stat(pid: u32) -> Option<Vec<String>> {
        let text = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let (_, rest) = text.rsplit_once(") ")?;
        Some(rest.split_whitespace().map(str::to_owned).collect())
    }

    fn alive(pid: u32) -> bool {
        stat(pid).is_some_and(|fields| fields[0] != "Z")
    }

    fn nice(pid: u32) -> i32 {
        stat(pid).unwrap()[16].parse().unwrap()
    }

    const BUSY: &str =
        "printf '1\\t1\\t1\\tready\\n'; read n; echo $$ > \"$PID_FILE\"; exec sleep 20";

    /// Joue le carnet dans un processus à part, tué par le test suivant.
    #[test]
    fn carnet_auxiliaire() {
        let Some(file) = std::env::var_os("PID_FILE") else {
            return;
        };
        let mut command = shell(BUSY);
        command.env("PID_FILE", file);
        if std::env::var_os("SANS_SUPERVISION").is_some() {
            let mut child = command
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            writeln!(child.stdin.as_mut().unwrap(), "1").unwrap();
            let _ = child.wait();
        } else {
            let stop = Stop::default();
            let limits = Limits {
                timeout: Duration::from_secs(20),
                ..LIMITS
            };
            let mut engine = Engine::start(command, Priority::Background, limits, &stop).unwrap();
            let _ = engine.exchange(&[b"1\n"], &stop);
        }
    }

    fn kill_notebook(file: &Path, supervised: bool) -> u32 {
        let _ = std::fs::remove_file(file);
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", "process::tests::carnet_auxiliaire"])
            .env("PID_FILE", file)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if !supervised {
            command.env("SANS_SUPERVISION", "1");
        }
        let mut notebook = command.spawn().unwrap();
        let read = || -> Option<u32> { std::fs::read_to_string(file).ok()?.trim().parse().ok() };
        wait_for("moteur occupé", Duration::from_secs(10), || {
            read().is_some()
        });
        let engine = read().unwrap();
        assert!(alive(engine));
        notebook.kill().unwrap();
        notebook.wait().unwrap();
        engine
    }

    #[test]
    fn mort_du_carnet_sans_moteur_orphelin() {
        let dir = folder("orphelin");
        let file = dir.join("pid");
        // Témoin : un lancement ordinaire laisse le moteur calculer sans carnet.
        let orphan = kill_notebook(&file, false);
        std::thread::sleep(Duration::from_millis(300));
        assert!(alive(orphan), "le témoin doit reproduire l'orphelin");
        // SAFETY: processus de ce test, vu vivant à la ligne précédente.
        unsafe { libc::kill(orphan as libc::pid_t, libc::SIGKILL) };

        let engine = kill_notebook(&file, true);
        wait_for("arrêt du moteur", Duration::from_secs(3), || {
            !alive(engine)
        });
        std::fs::remove_dir_all(dir).unwrap();
    }

    const ECHO: &str =
        "printf '1\\t1\\t1\\tready\\n'; while read n; do printf '1\\t1\\t1\\t%s\\n' \"$n\"; done";

    #[test]
    fn erreurs_du_moteur_reduites_a_un_code() {
        for (line, code) in [
            (
                "ggml_vulkan: ErrorOutOfDeviceMemory",
                Some("memoire_insuffisante"),
            ),
            (
                "failed to load model '/home/x/Projet secret.bin'",
                Some("modele_illisible"),
            ),
            ("whisper_init: loading model", None),
            ("set_abort_callback: call", None),
            ("ggml.c:12: GGML_ASSERT(a) failed", Some("assertion")),
            ("Aborted (core dumped)", Some("assertion")),
            ("un error dans une phrase", Some("autre_erreur")),
        ] {
            assert_eq!(complaint(line), code, "{line}");
        }
    }

    /// La sortie d'erreur est vidée : un moteur bavard ne se bloque pas.
    #[test]
    fn moteur_bavard_sur_sa_sortie_d_erreur() {
        let stop = Stop::default();
        let script = "head -c 1000000 /dev/zero | tr '\\0' 'x' >&2; printf '1\\t1\\t1\\tready\\n'; cat >/dev/null";
        Engine::start(shell(script), Priority::Live, LIMITS, &stop).unwrap();
    }

    #[test]
    fn moteur_garde_apres_la_fin_du_thread_qui_l_a_lance() {
        let stop = Stop::default();
        let signal = stop.clone();
        let mut engine = std::thread::spawn(move || {
            Engine::start(shell(ECHO), Priority::Live, LIMITS, &signal).unwrap()
        })
        .join()
        .unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(
            engine.exchange(&[b"encore", b"\n"], &stop).unwrap(),
            "encore"
        );
    }

    #[test]
    fn generation_moins_prioritaire_que_la_transcription() {
        let stop = Stop::default();
        let start = |priority| Engine::start(shell(ECHO), priority, LIMITS, &stop).unwrap();
        let (speech, report) = (start(Priority::Live), start(Priority::Background));
        assert_eq!(nice(speech.id()), nice(std::process::id()));
        assert_eq!(nice(report.id()), BACKGROUND_NICE.max(nice(speech.id())));
    }

    #[test]
    fn moteur_muet_absent_arrete_ou_hors_protocole() {
        let stop = Stop::default();
        let limits = Limits {
            timeout: Duration::from_millis(100),
            ..LIMITS
        };
        let start = |script: &str, limits| {
            Engine::start(shell(script), Priority::Live, limits, &stop).err()
        };
        let clock = Instant::now();
        assert_eq!(start("exec sleep 20", limits), Some(Failure::Timeout));
        assert!(clock.elapsed() < Duration::from_secs(3));
        assert_eq!(start("exit 3", LIMITS), Some(Failure::Exited));
        assert_eq!(start("echo bonjour", LIMITS), Some(Failure::Protocol));
        assert_eq!(
            start("printf '1\\t1\\t1\\terreur\\n'", LIMITS),
            Some(Failure::NotReady)
        );
        let absent = Command::new("/absent/moteur");
        assert_eq!(
            Engine::start(absent, Priority::Live, LIMITS, &stop).err(),
            Some(Failure::Launch)
        );
        stop.cancel();
        assert_eq!(start(ECHO, LIMITS), Some(Failure::Cancelled));
    }

    #[test]
    fn generation_suspendue_pendant_la_parole_puis_terminee() {
        const SLOW: &str = "printf '1\\t1\\t1\\tready\\n'; read n; sleep 0.3; printf '1\\t1\\t1\\tfini\\n'; read n";
        let stop = Stop::default();
        // L'échéance est plus courte que la suspension : elle ne doit pas la compter.
        let limits = Limits {
            timeout: Duration::from_millis(900),
            ..LIMITS
        };
        let mut report = Engine::start(shell(SLOW), Priority::Background, limits, &stop).unwrap();
        let pid = report.id();
        let state = || stat(pid).unwrap()[0].clone();
        let speech = LiveGuard::new();
        std::thread::scope(|scope| {
            let work = scope.spawn(|| report.exchange_yielding(&[b"1\n"], &stop, &|| true));
            wait_for("suspension", Duration::from_secs(2), || state() == "T");
            std::thread::sleep(Duration::from_millis(1200));
            assert_eq!(state(), "T");
            assert!(!work.is_finished());
            drop(speech);
            assert_eq!(work.join().unwrap().unwrap(), "fini");
        });
        assert_ne!(state(), "T");
        // Une demande que la personne attend n'est jamais suspendue.
        let mut question = Engine::start(shell(SLOW), Priority::Background, limits, &stop).unwrap();
        let _speech = LiveGuard::new();
        assert_eq!(question.exchange(&[b"1\n"], &stop).unwrap(), "fini");
    }
}
