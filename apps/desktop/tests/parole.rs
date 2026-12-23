mod common;

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use carnet_core::Track;
use zveno::capture::pcm::{Block, FRAMES, PERIOD, Stamp};
use zveno::speech::{Config, Decoder, Stream, Whisper};

struct Double {
    answers: VecDeque<Result<&'static str, &'static str>>,
    sizes: Vec<usize>,
}

impl Decoder for Double {
    fn decode(&mut self, pcm: &[i16]) -> Result<String, &'static str> {
        self.sizes.push(pcm.len());
        self.answers.pop_front().unwrap().map(str::to_owned)
    }
}

fn double(answers: impl IntoIterator<Item = Result<&'static str, &'static str>>) -> Mutex<Double> {
    Mutex::new(Double {
        answers: answers.into_iter().collect(),
        sizes: Vec::new(),
    })
}

fn block(start: Instant, seq: u32, voice: bool) -> Block {
    Block {
        stamp: Stamp {
            sequence: seq.into(),
            start: start + PERIOD * seq,
            received: start + PERIOD * (seq + 1),
        },
        pcm: [if voice { 1500 } else { 0 }; FRAMES],
        peak: 0.1,
    }
}

#[test]
fn chevauchement_borne_doublon_silence_et_dernier_mot() {
    let decoder = double([Ok("Lire le plan"), Ok("le plan PDF"), Ok("PDF confirmé")]);
    let start = Instant::now();
    let mut stream = Stream::new(
        &decoder,
        common::sid("ESSAI"),
        "c1".into(),
        Track::Microphone,
        start,
    );
    for seq in 0..999 {
        assert!(stream.push(block(start, seq, true)).unwrap().is_none());
    }
    let first = stream.push(block(start, 999, true)).unwrap().unwrap();
    assert_eq!((first.segment.start_ms, first.end_ms), (0, 20_000));
    assert!(stream.push(block(start, 999, true)).unwrap().is_none());
    for seq in 1000..1020 {
        assert!(
            stream
                .push(block(start, seq, seq == 1000))
                .unwrap()
                .is_none()
        );
    }
    let second = stream.push(block(start, 1020, false)).unwrap().unwrap();
    assert_eq!(second.segment.text, "PDF");
    assert_eq!((second.segment.start_ms, second.end_ms), (20_000, 20_020));
    stream.push(block(start, 1021, true)).unwrap();
    assert_eq!(
        stream.finish().unwrap().unwrap().segment.text,
        "PDF confirmé"
    );
    assert!(stream.finish().unwrap().is_none());
    assert_eq!(
        decoder.lock().unwrap().sizes,
        [320000, (15 + 21) * 320, 320]
    );
}

#[test]
fn bruit_bref_suivi_de_silence_non_decode() {
    let decoder = double([Ok("Bonjour à tous")]);
    let start = Instant::now();
    let mut stream = Stream::new(
        &decoder,
        common::sid("ESSAI"),
        "c1".into(),
        Track::Microphone,
        start,
    );
    let mut seq = 0;
    let mut push = |voice: bool, count: u32| {
        let mut out = Vec::new();
        for _ in 0..count {
            out.extend(stream.push(block(start, seq, voice)).unwrap());
            seq += 1;
        }
        out
    };
    // Clic de 60 ms puis silence : aucun appel au décodeur.
    assert!(push(true, 3).is_empty());
    assert!(push(false, 40).is_empty());
    // Phrase de 240 ms puis silence : décodée une fois.
    assert!(push(true, 12).is_empty());
    assert!(push(false, 19).is_empty());
    let segments = push(false, 1);
    assert_eq!(segments.len(), 1);
    assert_eq!(segments[0].segment.text, "Bonjour à tous");
    assert_eq!(decoder.lock().unwrap().sizes.len(), 1);
}

#[test]
fn trou_et_pause_vident_le_contexte_et_reprise_unique_sur_crash() {
    let decoder = double([
        Err("crash"),
        Ok("avant"),
        Ok("avant aussi"),
        Err("erreur"),
        Err("crash"),
    ]);
    let now = Instant::now();
    let mut stream = Stream::new(
        &decoder,
        common::sid("ESSAI"),
        "c1".into(),
        Track::Output,
        now,
    );
    stream.push(block(now, 0, true)).unwrap();
    let first = stream.push(block(now, 4, true)).unwrap().unwrap();
    assert_eq!(first.segment.text, "avant");
    assert_eq!(
        stream.finish().unwrap().unwrap().segment.text,
        "avant aussi"
    );
    stream.push(block(now, 10, true)).unwrap();
    assert_eq!(stream.finish(), Err("crash"));
    assert!(stream.finish().unwrap().is_none());
    assert_eq!(decoder.lock().unwrap().sizes, [FRAMES; 5]);
}

#[test]
fn echec_avant_un_trou_conserve_le_premier_bloc_apres_reprise() {
    let decoder = double([Err("erreur"), Err("erreur"), Ok("après")]);
    let start = Instant::now();
    let mut stream = Stream::new(
        &decoder,
        common::sid("ESSAI"),
        "c1".into(),
        Track::Microphone,
        start,
    );
    stream.push(block(start, 0, true)).unwrap();
    assert_eq!(stream.push(block(start, 3, true)), Err("erreur"));
    let last = stream.finish().unwrap().unwrap();
    assert_eq!((last.segment.start_ms, last.end_ms), (60, 80));
    assert_eq!(last.segment.text, "après");
    assert_eq!(decoder.lock().unwrap().sizes, [FRAMES; 3]);
}

#[test]
#[ignore = "Essai local volontaire sur une phrase eSpeak fictive et le modèle T02 en cache"]
fn whisper_local_sur_voix_fictive() {
    let decoder = Mutex::new(Whisper::new(Config::local().unwrap()));
    let short = decode_clip(
        &decoder,
        "Nous allons garder le fichier PDF pour le projet Atlas.",
    );
    assert!(short.chars().any(char::is_alphanumeric));
    let long = decode_clip(
        &decoder,
        "Pour préparer la prochaine réunion chaque équipe doit choisir un exemple simple avec des données fictives et vérifier que le fichier reste lisible sur une autre machine avant de nous communiquer les résultats de cette expérience le vendredi matin",
    );
    assert!(
        long.to_lowercase().contains("vendredi matin"),
        "fin tronquée ou mal reconnue"
    );
}

fn decode_clip(decoder: &Mutex<Whisper>, phrase: &str) -> String {
    use std::io::Write;
    use std::process::{Command, Stdio};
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
        .write_all(phrase.as_bytes())
        .unwrap();
    let out = voice.wait_with_output().unwrap();
    assert!(out.status.success());
    let start = Instant::now();
    let mut stream = Stream::new(
        decoder,
        common::sid("DEV"),
        "fictif".into(),
        Track::Microphone,
        start,
    );
    let mut results = Vec::new();
    for (i, chunk) in out.stdout.chunks(FRAMES * 2).enumerate() {
        let mut frame = block(start, i as u32, false);
        for (pair, sample) in chunk.as_chunks::<2>().0.iter().zip(&mut frame.pcm) {
            *sample = i16::from_le_bytes(*pair);
        }
        results.extend(stream.push(frame).unwrap());
    }
    results.extend(stream.finish().unwrap());
    assert!(!results.is_empty());
    for result in &results {
        println!(
            "{} à {} ms · {}",
            result.segment.start_ms, result.end_ms, result.segment.text
        );
        assert!(result.segment.text.chars().any(char::is_alphanumeric));
    }
    results
        .into_iter()
        .map(|f| f.segment.text)
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn deux_pistes_meme_sequence_et_relivraison_apres_redemarrage() {
    use zveno::storage::{Erasure, Request, Saver, Store};
    let decoder = double([Ok("micro"), Ok("sortie")]);
    let start = Instant::now();
    let dir = common::scratch("t03", "reprise");
    let session = common::sid("test");
    let (mut store, book) = Store::open(&dir).unwrap();
    store.begin_session(&session, 0).unwrap();
    let (saver, _acks) = Saver::spawn(store, book, || {});
    let mut confirmed = vec![];
    for track in [Track::Microphone, Track::Output] {
        let mut stream = Stream::new(&decoder, session.clone(), "c1".into(), track, start);
        stream.push(block(start, 5, true)).unwrap();
        let item = stream.finish().unwrap().unwrap();
        let (reply, written) = std::sync::mpsc::sync_channel(1);
        let items = vec![item.clone()];
        saver
            .send(Request::Voice {
                items,
                notes: vec![],
                reply,
            })
            .unwrap();
        let written = written.recv().unwrap();
        assert!(written.failed.is_none());
        assert_eq!(written.saved, std::slice::from_ref(&item));
        confirmed.push(item);
    }
    drop(saver.close());
    let (mut store, _) = Store::open(&dir).unwrap();
    assert_ne!(confirmed[0].segment.id, confirmed[1].segment.id);
    for item in &confirmed {
        store.record_final(item).unwrap();
        let transcript = store.load_transcript(&session).unwrap();
        assert_eq!(transcript.current(&item.segment.id), Some(&item.segment));
        let mut conflict = item.clone();
        conflict.segment.text = "conflit".into();
        assert!(store.record_final(&conflict).is_err());
    }
    assert_eq!(store.inventory(&session).unwrap().segments, 2);
    store.erase(&session, Erasure::Verbatim, 123).unwrap();
    assert!(store.record_final(&confirmed[0]).is_err());
    assert_eq!(store.inventory(&session).unwrap().segments, 0);
}

#[test]
fn echec_vulkan_rejoue_sur_cpu_et_y_reste() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    let dir = common::scratch("t03", "vulkan");
    fs::create_dir(&dir).unwrap();
    let cpu = dir.join("whisper");
    let gpu = dir.join("whisper-vk");
    fs::write(&gpu, "#!/bin/sh\necho gpu >> \"$1\"\nexit 3\n").unwrap();
    fs::write(
        &cpu,
        r#"#!/bin/sh
set -eu
test "$#" -eq 2
echo cpu >> "$1"
printf '0\t0\t0\tready\n'
while read -r lang frames; do
    test "$lang" = fr
    dd bs=2 count="$frames" iflag=fullblock status=none >/dev/null
    printf '0\t0\t0\ttexte\n'
done
"#,
    )
    .unwrap();
    for path in [&gpu, &cpu] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let trace = dir.join("lancements");
    let decoder = Mutex::new(Whisper::new(Config {
        program: cpu,
        model: trace.clone(),
        english: false,
        gpu: true,
    }));
    let start = Instant::now();
    let mut stream = Stream::new(
        &decoder,
        common::sid("test"),
        "c1".into(),
        Track::Output,
        start,
    );
    for i in 0..10 {
        stream.push(block(start, i, true)).unwrap();
    }
    assert_eq!(fs::read_to_string(&trace).unwrap(), "gpu\n");
    assert_eq!(stream.finish().unwrap().unwrap().segment.text, "texte");
    stream.push(block(start, 10, true)).unwrap();
    assert_eq!(stream.finish().unwrap().unwrap().segment.text, "texte");
    assert!(decoder.lock().unwrap().cpu_fallback());
    assert_eq!(fs::read_to_string(trace).unwrap(), "gpu\ncpu\n");
}

#[test]
fn estimation_du_gain_sur_les_deux_moteurs() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    let dir = common::scratch("t03", "estimation");
    fs::create_dir(&dir).unwrap();
    let engine = |path: &std::path::Path, delay: &str| {
        let script = format!(
            r#"#!/bin/sh
set -eu
printf '0\t0\t0\tready\n'
while read -r lang frames; do
    dd bs=2 count="$frames" iflag=fullblock status=none >/dev/null
    sleep {delay}
    printf '0\t0\t0\ttexte\n'
done
"#
        );
        fs::write(path, script).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    };
    let config = Config {
        program: dir.join("whisper"),
        model: dir.join("modele"),
        english: true,
        gpu: false,
    };
    engine(&config.program, "0.6");
    engine(&dir.join("whisper-vk"), "0.1");
    let speed = zveno::speech::measure_speed(&config).unwrap();
    assert!(speed.cpu >= Duration::from_millis(600), "{speed:?}");
    assert!(speed.gpu >= Duration::from_millis(100), "{speed:?}");
    assert!(speed.worth_it(), "{speed:?}");
    // Une carte inutilisable ne donne pas de chiffre, même si le processeur répond.
    fs::write(dir.join("whisper-vk"), "#!/bin/sh\nexit 3\n").unwrap();
    assert!(zveno::speech::measure_speed(&config).is_err());
}

#[test]
#[ignore = "Mesure locale volontaire, moteurs et modèle réels requis"]
fn estimation_reelle() {
    let speed = zveno::speech::measure_speed(&Config::local().unwrap()).unwrap();
    println!("{speed:?}, à activer : {}", speed.worth_it());
}

#[test]
fn sortie_du_processus_natif_ne_tue_pas_le_carnet() {
    let decoder = Mutex::new(Whisper::new(Config {
        program: "/bin/false".into(),
        model: "/dev/null".into(),
        english: false,
        gpu: false,
    }));
    let start = Instant::now();
    let mut stream = Stream::new(
        &decoder,
        common::sid("test"),
        "c1".into(),
        Track::Output,
        start,
    );
    stream.push(block(start, 1, true)).unwrap();
    assert_eq!(stream.finish(), Err("Moteur local interrompu"));
    assert!(stream.finish().unwrap().is_none());
}
