//! C22 · Journal technique local, pour comprendre après coup ce qui a fonctionné ou non.
//!
//! **Aucun texte libre n'y entre.** Un champ est un nombre, une durée, un oui ou non, ou un
//! code écrit dans le programme (`&'static str`). Ni parole, ni note, ni titre, ni participant,
//! ni lien, ni chemin, ni message d'erreur composé.
//!
//! `write` ne bloque jamais : elle dépose la ligne dans une file bornée, vidée par un thread.
//! File pleine : la ligne est comptée comme perdue. Sans `start`, tout est sans effet (tests).
//!
//! Pas de `tracing` : ses macros acceptent tout texte, et `tracing-appender` borne le nombre de
//! fichiers, pas leur taille. La file est celle de la bibliothèque standard.
use carnet_core::t;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

/// Décision du porteur du 22 décembre 2026.
pub const KEPT_DAYS: i64 = 14;
pub const KEPT_BYTES: u64 = 20_000_000;
const QUEUE: usize = 2048;
const LEVEL_FILE: &str = "niveau";
const RUNNING_FILE: &str = "en-cours";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Error,
    Warn,
    Info,
    Debug,
}

impl Level {
    fn name(self) -> &'static str {
        match self {
            Self::Error => "ERREUR",
            Self::Warn => "ALERTE",
            Self::Info => "INFO",
            Self::Debug => "DEBUG",
        }
    }
}

/// Niveau choisi dans les Réglages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Detail {
    /// Erreurs et alertes.
    Errors,
    #[default]
    Info,
    Debug,
}

impl Detail {
    pub const ALL: [Self; 3] = [Self::Errors, Self::Info, Self::Debug];

    pub fn label(self) -> &'static str {
        match self {
            Self::Errors => t!("Erreurs", "Errors"),
            Self::Info => "Info",
            Self::Debug => "Debug",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Errors => "erreurs",
            Self::Info => "info",
            Self::Debug => "debug",
        }
    }

    fn admits(self, level: Level) -> bool {
        level
            <= match self {
                Self::Errors => Level::Warn,
                Self::Info => Level::Info,
                Self::Debug => Level::Debug,
            }
    }
}

/// Valeur d'un champ. Pas de variante pour un texte composé, c'est voulu.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Value {
    Number(i64),
    Flag(bool),
    /// Écrite en millisecondes.
    Time(Duration),
    Code(&'static str),
}

impl Value {
    fn plain(self) -> String {
        match self {
            Self::Number(n) => n.to_string(),
            Self::Flag(b) => if b { "oui" } else { "non" }.into(),
            Self::Time(d) => format!("{} ms", d.as_millis()),
            Self::Code(c) => c.into(),
        }
    }
}

macro_rules! numbers {
    ($($t:ty)*) => {$(
        impl From<$t> for Value {
            fn from(n: $t) -> Self {
                Self::Number(i64::try_from(n).unwrap_or(i64::MAX))
            }
        }
    )*};
}
numbers!(u8 u16 u32 u64 usize i32 i64);

impl From<bool> for Value {
    fn from(b: bool) -> Self {
        Self::Flag(b)
    }
}
impl From<Duration> for Value {
    fn from(d: Duration) -> Self {
        Self::Time(d)
    }
}
impl From<&'static str> for Value {
    fn from(code: &'static str) -> Self {
        Self::Code(code)
    }
}

pub type Fields<'a> = &'a [(&'static str, Value)];

fn line(level: Level, event: &'static str, fields: Fields<'_>) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(96);
    let now = jiff::Zoned::now().strftime("%Y-%m-%dT%H:%M:%S%.3f%:z");
    let _ = write!(out, "{now} {:<6} {event}", level.name());
    for (name, value) in fields {
        let _ = match value {
            Value::Number(n) => write!(out, " {name}={n}"),
            Value::Flag(b) => write!(out, " {name}={}", if *b { "oui" } else { "non" }),
            Value::Time(d) => write!(out, " {name}_ms={}", d.as_millis()),
            Value::Code(c) if c.contains(char::is_whitespace) => write!(out, " {name}=\"{c}\""),
            Value::Code(c) => write!(out, " {name}={c}"),
        };
    }
    out.push('\n');
    out
}

enum Message {
    Line(String),
    /// Répond une fois tout ce qui précède écrit.
    Flush(SyncSender<()>),
    Erase(SyncSender<io::Result<()>>),
}

struct Log {
    dir: PathBuf,
    send: SyncSender<Message>,
    lost: Arc<AtomicU64>,
}

static LOG: OnceLock<Log> = OnceLock::new();
static DETAIL: AtomicU8 = AtomicU8::new(1);

pub fn detail() -> Detail {
    Detail::ALL[usize::from(DETAIL.load(Ordering::Relaxed)).min(2)]
}

/// Emplacement habituel : `~/.local/state/zveno`, données jetables selon XDG.
pub fn default_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state"))
        })?;
    Some(base.join("zveno"))
}

/// Ouvre le journal une seule fois par processus. Un échec laisse l'application sans journal.
pub fn start(dir: &Path) -> io::Result<()> {
    crate::storage::private_dir(dir).map_err(|_| io::ErrorKind::PermissionDenied)?;
    let saved = fs::read_to_string(dir.join(LEVEL_FILE)).unwrap_or_default();
    let detail = Detail::ALL
        .iter()
        .position(|d| d.key() == saved.trim())
        .unwrap_or(1);
    if LOG.set(Log::open(dir, KEPT_DAYS, KEPT_BYTES)?).is_ok() {
        DETAIL.store(detail as u8, Ordering::Relaxed);
        catch_panics(dir.to_owned());
    }
    Ok(())
}

/// Le message d'un plantage peut citer du texte (découpe d'une chaîne) : lieu seulement.
fn catch_panics(dir: PathBuf) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let (file, at) = info
            .location()
            .map_or(("inconnu", 0), |l| (l.file(), l.line()));
        // `file` vient du compilateur, mais son type ne le dit pas : écrire la ligne ici.
        let head = line(
            Level::Error,
            "application.plantage",
            &[("ligne", at.into())],
        );
        let text = format!("{} fichier={file}\n", head.trim_end());
        // Écriture directe : le processus peut s'arrêter avant le thread du journal.
        let _ = Files::new(dir.clone(), KEPT_DAYS, KEPT_BYTES).append(&text);
        previous(info);
    }));
}

pub fn write(level: Level, event: &'static str, fields: Fields<'_>) {
    let Some(log) = LOG.get() else { return };
    if detail().admits(level) {
        log.push(line(level, event, fields));
    }
}

impl Log {
    fn open(dir: &Path, days: i64, total: u64) -> io::Result<Self> {
        let (send, receive) = mpsc::sync_channel(QUEUE);
        let lost = Arc::new(AtomicU64::new(0));
        let mut files = Files::new(dir.to_owned(), days, total);
        let missed = lost.clone();
        std::thread::Builder::new()
            .name("journal".into())
            .spawn(move || {
                for message in receive {
                    match message {
                        Message::Line(text) => {
                            if files.append(&text).is_err() {
                                missed.fetch_add(1, Ordering::Relaxed);
                                continue;
                            }
                            let count = missed.swap(0, Ordering::Relaxed);
                            let fields = [("nombre", count.into())];
                            if count > 0
                                && files
                                    .append(&line(Level::Warn, "journal.lignes_perdues", &fields))
                                    .is_err()
                            {
                                missed.fetch_add(count, Ordering::Relaxed);
                            }
                        }
                        Message::Flush(done) => {
                            let _ = done.send(());
                        }
                        Message::Erase(done) => {
                            let _ = done.send(files.erase());
                        }
                    }
                }
            })?;
        Ok(Self {
            dir: dir.to_owned(),
            send,
            lost,
        })
    }

    fn push(&self, text: String) {
        if self.send.try_send(Message::Line(text)).is_err() {
            self.lost.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn flush(&self) {
        let (send, receive) = mpsc::sync_channel(1);
        if self.send.send(Message::Flush(send)).is_ok() {
            let _ = receive.recv_timeout(Duration::from_secs(2));
        }
    }
}

pub fn error(event: &'static str, fields: Fields<'_>) {
    write(Level::Error, event, fields);
}
pub fn warn(event: &'static str, fields: Fields<'_>) {
    write(Level::Warn, event, fields);
}
pub fn info(event: &'static str, fields: Fields<'_>) {
    write(Level::Info, event, fields);
}
pub fn debug(event: &'static str, fields: Fields<'_>) {
    write(Level::Debug, event, fields);
}

/// Dossier du journal, absent s'il n'a pas pu s'ouvrir.
pub fn dir() -> Option<&'static Path> {
    LOG.get().map(|log| log.dir.as_path())
}

/// Change le niveau tout de suite et pour les prochains lancements.
pub fn set_detail(detail: Detail) -> io::Result<()> {
    DETAIL.store(detail as u8, Ordering::Relaxed);
    let Some(log) = LOG.get() else { return Ok(()) };
    // Écrit quel que soit le niveau, pour lire le reste correctement.
    log.push(line(
        Level::Info,
        "journal.niveau",
        &[("choix", detail.key().into())],
    ));
    private_file(&log.dir.join(LEVEL_FILE), OpenOptions::new().truncate(true))?
        .write_all(detail.key().as_bytes())
}

/// La base est ouverte : note si le lancement précédent s'est terminé sans prévenir.
pub fn running() {
    let Some(log) = LOG.get() else { return };
    let marker = log.dir.join(RUNNING_FILE);
    if marker.exists() {
        warn("application.arret_precedent_anormal", &[]);
    }
    let _ = private_file(&marker, OpenOptions::new().truncate(true));
}

/// Fermeture normale. Attend l'écriture des dernières lignes.
pub fn stopped() {
    let Some(log) = LOG.get() else { return };
    info("application.arret", &[]);
    log.flush();
    let _ = fs::remove_file(log.dir.join(RUNNING_FILE));
}

/// Attend l'écriture des lignes déposées, avant une sortie immédiate.
pub fn flush() {
    if let Some(log) = LOG.get() {
        log.flush();
    }
}

/// Efface tous les fichiers du journal. Le niveau choisi reste.
pub fn erase() -> io::Result<()> {
    let Some(log) = LOG.get() else { return Ok(()) };
    let closed = || io::Error::from(io::ErrorKind::BrokenPipe);
    let (send, receive) = mpsc::sync_channel(1);
    log.send.send(Message::Erase(send)).map_err(|_| closed())?;
    receive
        .recv_timeout(Duration::from_secs(5))
        .map_err(|_| closed())?
}

/// Place occupée par le journal, en octets.
pub fn size() -> u64 {
    dir().map_or(0, |dir| listed(dir).iter().map(|(.., size)| size).sum())
}

/// Archive neuve dans `to`, à transmettre pour analyse : `systeme.txt` et les fichiers du
/// journal. `state` décrit l'application.
pub fn export(to: &Path, state: Fields<'_>) -> io::Result<PathBuf> {
    let log = LOG
        .get()
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    info("journal.export", &[]);
    log.flush();
    let mut entries = vec![("systeme.txt".to_owned(), system(state).into_bytes())];
    for (day, part, _) in listed(&log.dir) {
        let name = name_of(&day, part);
        entries.push((name.clone(), fs::read(log.dir.join(name))?));
    }
    let name = jiff::Zoned::now()
        .strftime("diagnostic-zveno-%Y%m%d-%H%M%S.zip")
        .to_string();
    let path = to.join(name);
    let mut out = private_file(&path, OpenOptions::new().create_new(true))?;
    let written = out
        .write_all(&crate::zip::pack(&entries))
        .and_then(|()| out.sync_all());
    if written.is_err() {
        // Disque plein : ne pas laisser une archive tronquée.
        let _ = fs::remove_file(&path);
    }
    written.map(|()| path)
}

/// Informations du poste utiles au diagnostic, sans nom de machine, de compte ni adresse.
fn system(state: Fields<'_>) -> String {
    use std::fmt::Write as _;
    let read = |path: &str| fs::read_to_string(path).unwrap_or_default();
    let after = |text: &str, key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key))
            .map(|v| v.trim_matches([' ', '\t', ':', '=', '"']).to_owned())
            .unwrap_or_else(|| "inconnu".into())
    };
    let cards: Vec<String> = fs::read_dir("/sys/class/drm")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name.strip_prefix("card")
                .is_some_and(|n| n.parse::<u32>().is_ok())
        })
        .map(|e| {
            let id =
                |f: &str| fs::read_to_string(e.path().join("device").join(f)).unwrap_or_default();
            format!("{}:{}", id("vendor").trim(), id("device").trim())
        })
        .collect();
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_else(|_| "inconnu".into());
    let mut out = String::new();
    for (name, value) in [
        ("systeme", after(&read("/etc/os-release"), "PRETTY_NAME=")),
        (
            "noyau",
            read("/proc/sys/kernel/osrelease").trim().to_owned(),
        ),
        ("bureau", desktop),
        ("processeur", after(&read("/proc/cpuinfo"), "model name")),
        ("cartes_graphiques", cards.join(", ")),
    ] {
        let _ = writeln!(out, "{name} : {value}");
    }
    for (name, value) in machine().iter().chain(state) {
        let _ = writeln!(out, "{name} : {}", value.plain());
    }
    out
}

/// Poste, sans nom de machine ni de compte.
pub fn machine() -> [(&'static str, Value); 6] {
    let memory = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let mega = |key: &str| {
        memory
            .lines()
            .find_map(|l| {
                l.strip_prefix(key)?
                    .trim()
                    .strip_suffix(" kB")?
                    .parse()
                    .ok()
            })
            .map_or(0, |kb: u64| kb / 1024)
    };
    [
        ("version", env!("CARGO_PKG_VERSION").into()),
        (
            "coeurs",
            std::thread::available_parallelism()
                .map_or(0, |n| n.get())
                .into(),
        ),
        ("memoire_mio", mega("MemTotal:").into()),
        ("memoire_libre_mio", mega("MemAvailable:").into()),
        (
            "moteurs_compatibles",
            crate::process::engines_supported().into(),
        ),
        (
            "wayland",
            std::env::var_os("WAYLAND_DISPLAY").is_some().into(),
        ),
    ]
}

/// Mémoire occupée par Zveno seul, sans les moteurs, en Mio.
pub fn own_memory() -> u64 {
    fs::read_to_string("/proc/self/statm")
        .ok()
        .and_then(|s| s.split(' ').nth(1)?.parse::<u64>().ok())
        .map_or(0, |pages| pages * 4096 / (1024 * 1024))
}

/// Une mesure au plus par période, par exemple pour un affichage lent.
pub struct Every {
    period: Duration,
    last: Option<Instant>,
}

impl Every {
    pub fn new(period: Duration) -> Self {
        Self { period, last: None }
    }

    pub fn due(&mut self) -> bool {
        let now = Instant::now();
        let due = self.last.is_none_or(|t| now - t >= self.period);
        if due {
            self.last = Some(now);
        }
        due
    }
}

fn private_file(path: &Path, options: &mut OpenOptions) -> io::Result<File> {
    options
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
}

/// Le journal d'un plantage peut purger en même temps : un fichier déjà parti convient.
fn discard(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn name_of(day: &str, part: u32) -> String {
    format!("zveno-{day}-{part:03}.log")
}

/// Seuls les noms exacts du journal sont lus, copiés ou effacés.
fn listed(dir: &Path) -> Vec<(String, u32, u64)> {
    let mut found: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let stem = name.strip_prefix("zveno-")?.strip_suffix(".log")?;
            let (day, part) = stem.rsplit_once('-')?;
            day.parse::<jiff::civil::Date>().ok()?;
            let part = part.parse().ok()?;
            let kind = entry.metadata().ok()?;
            (kind.is_file() && name == name_of(day, part))
                .then(|| (day.to_owned(), part, kind.len()))
        })
        .collect();
    found.sort();
    found
}

/// Fichiers d'un jour, découpés pour que l'effacement du plus ancien libère peu à la fois.
struct Files {
    dir: PathBuf,
    days: i64,
    total: u64,
    open: Option<(String, u32, File, u64)>,
}

impl Files {
    fn new(dir: PathBuf, days: i64, total: u64) -> Self {
        Self {
            dir,
            days,
            total,
            open: None,
        }
    }

    fn append(&mut self, text: &str) -> io::Result<()> {
        self.append_on(jiff::Zoned::now().date(), text)
    }

    fn append_on(&mut self, today: jiff::civil::Date, text: &str) -> io::Result<()> {
        let day = today.to_string();
        let part_size = self.total / 5;
        let fits = |size: u64| size == 0 || size + text.len() as u64 <= part_size;
        if !self
            .open
            .as_ref()
            .is_some_and(|(d, _, _, size)| *d == day && fits(*size))
        {
            self.open = None;
            let last = listed(&self.dir).into_iter().rfind(|(d, ..)| *d == day);
            let (part, size) = match last {
                Some((_, part, size)) if fits(size) => (part, size),
                Some((_, part, _)) => (part + 1, 0),
                None => (1, 0),
            };
            self.purge(today, part_size)?;
            let file = private_file(
                &self.dir.join(name_of(&day, part)),
                OpenOptions::new().append(true),
            )?;
            self.open = Some((day, part, file, size));
        }
        let (.., file, size) = self.open.as_mut().expect("fichier ouvert ci-dessus");
        let written = file.write_all(text.as_bytes());
        match written {
            Ok(()) => *size += text.len() as u64,
            // Rouvrir à la prochaine ligne.
            Err(_) => self.open = None,
        }
        written
    }

    /// Garde la place d'un fichier plein, pour ne jamais dépasser le total.
    fn purge(&self, today: jiff::civil::Date, reserve: u64) -> io::Result<()> {
        let files = listed(&self.dir);
        let mut used: u64 = files.iter().map(|(.., size)| size).sum();
        for (day, part, size) in files {
            let date: jiff::civil::Date = day.parse().expect("nom vérifié");
            let age = date
                .until(today)
                .map_or(0, |span| i64::from(span.get_days()));
            if age >= self.days || used + reserve > self.total {
                discard(&self.dir.join(name_of(&day, part)))?;
                used -= size;
            }
        }
        Ok(())
    }

    fn erase(&mut self) -> io::Result<()> {
        self.open = None;
        for (day, part, _) in listed(&self.dir) {
            discard(&self.dir.join(name_of(&day, part)))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("zveno-c22-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn ligne_lisible_et_niveaux() {
        let text = line(
            Level::Info,
            "essai",
            &[
                ("nombre", 3u64.into()),
                ("duree", Duration::from_millis(1500).into()),
                ("actif", true.into()),
                ("cause", "Tampon plein".into()),
            ],
        );
        assert!(
            text.ends_with(
                "INFO   essai nombre=3 duree_ms=1500 actif=oui cause=\"Tampon plein\"\n"
            ),
            "{text}"
        );
        assert!(Detail::Errors.admits(Level::Warn) && !Detail::Errors.admits(Level::Info));
        assert!(Detail::Info.admits(Level::Info) && !Detail::Info.admits(Level::Debug));
        assert!(Detail::Debug.admits(Level::Debug));
    }

    #[test]
    fn conservation_bornee_en_jours_et_en_place_sans_toucher_aux_autres_fichiers() {
        let dir = folder("conservation");
        for other in [
            "notes.txt",
            "zveno-2020-01-01.log",
            "zveno-nimporte-001.log",
        ] {
            fs::write(dir.join(other), "à garder").unwrap();
        }
        let start: jiff::civil::Date = "2026-12-22".parse().unwrap();
        let mut files = Files::new(dir.clone(), 14, 1000);
        for i in 0..20 {
            let day = start.checked_add(jiff::Span::new().days(i)).unwrap();
            files.append_on(day, "une ligne\n").unwrap();
        }
        let kept = listed(&dir);
        assert_eq!(kept.len(), 14);
        assert_eq!(kept[0].0, "2026-12-28");
        // Beaucoup de lignes le même jour : le total reste tenu, les dernières restent.
        let day = "2027-01-10".parse().unwrap();
        for i in 0..500 {
            files.append_on(day, &format!("ligne {i:04}\n")).unwrap();
            let used: u64 = listed(&dir).iter().map(|(.., s)| s).sum();
            assert!(used <= 1000, "{used} octets");
        }
        let (last, part, _) = listed(&dir).pop().unwrap();
        let text = fs::read_to_string(dir.join(name_of(&last, part))).unwrap();
        assert!(text.ends_with("ligne 0499\n"));
        files.erase().unwrap();
        assert!(listed(&dir).is_empty());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
        fs::remove_dir_all(dir).unwrap();
    }

    /// Huit threads écrivent ensemble : aucune ligne mêlée, l'ordre de chacun est gardé, et toute
    /// ligne absente est comptée.
    #[test]
    fn plusieurs_threads_sans_ligne_melee_ni_perte_cachee() {
        const EACH: usize = 5000;
        let dir = folder("threads");
        let log = Log::open(&dir, 14, KEPT_BYTES).unwrap();
        let slowest = std::thread::scope(|scope| {
            let jobs: Vec<_> = (0..8usize)
                .map(|t| {
                    let log = &log;
                    scope.spawn(move || {
                        let mut slowest = Duration::ZERO;
                        for i in 0..EACH {
                            let text = line(
                                Level::Debug,
                                "essai",
                                &[("t", t.into()), ("i", i.into()), ("fin", "x".into())],
                            );
                            let start = Instant::now();
                            log.push(text);
                            slowest = slowest.max(start.elapsed());
                        }
                        slowest
                    })
                })
                .collect();
            jobs.into_iter().map(|j| j.join().unwrap()).max().unwrap()
        });
        // La file s'est vidée : cette ligne passe et fait écrire le compte des pertes.
        log.flush();
        log.push(line(Level::Info, "derniere", &[]));
        log.flush();
        let text: String = listed(&dir)
            .iter()
            .map(|(d, p, _)| fs::read_to_string(dir.join(name_of(d, *p))).unwrap())
            .collect();
        let (mut seen, mut lost, mut next) = (0, 0, [0usize; 8]);
        let number = |l: &str, key: &str| -> usize {
            l.split(key)
                .nth(1)
                .unwrap()
                .split(' ')
                .next()
                .unwrap()
                .parse()
                .unwrap()
        };
        for l in text.lines() {
            if l.contains(" essai ") {
                assert!(l.starts_with("20") && l.ends_with(" fin=x"), "{l}");
                assert_eq!(l.matches(" t=").count(), 1, "{l}");
                let (t, i) = (number(l, " t="), number(l, " i="));
                assert!(i >= next[t], "ordre du thread {t}");
                next[t] = i + 1;
                seen += 1;
            } else if l.contains("journal.lignes_perdues") {
                lost += number(l, " nombre=");
            }
        }
        println!("{seen} écrites, {lost} comptées perdues, dépôt le plus lent {slowest:?}");
        assert_eq!(seen + lost, 8 * EACH);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reprise_du_fichier_du_jour_et_lien_refuse() {
        let dir = folder("reprise");
        let day = "2026-12-22".parse().unwrap();
        for _ in 0..2 {
            let mut files = Files::new(dir.clone(), 14, 1000);
            files.append_on(day, "a\n").unwrap();
        }
        let path = dir.join(name_of("2026-12-22", 1));
        assert_eq!(fs::read_to_string(&path).unwrap(), "a\na\n");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // Un lien placé là n'est jamais suivi.
        let target = dir.join("cible");
        fs::write(&target, "intacte").unwrap();
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        let mut files = Files::new(dir.clone(), 14, 1000);
        assert!(files.append_on(day, "b\n").is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), "intacte");
        fs::remove_dir_all(dir).unwrap();
    }
}
