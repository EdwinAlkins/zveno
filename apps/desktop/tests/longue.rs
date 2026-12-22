//! Rejeu A05 en temps accéléré. Aucun accès aux sources réelles ou au lot réservé.
mod common;

use std::sync::Mutex;
use std::time::{Duration, Instant};

use carnet_core::{SessionId, SourceRef, Track, capture::Capture, synthesis::Selection};
use zveno::{
    capture::pcm::{self, PERIOD},
    inference::{Preview, Simulation},
    speech::{Decoder, Stream},
    storage::{Request, Saver, Store},
};

struct Witness;
impl Decoder for Witness {
    fn decode(&mut self, pcm: &[i16]) -> Result<String, &'static str> {
        assert!(
            pcm.iter().all(|v| v.unsigned_abs() < 24_000),
            "témoin de pause transmis"
        );
        Ok("repère".into())
    }
}

fn run(interrupt: bool) {
    let dir = common::scratch("a05", if interrupt { "pause" } else { "continu" });
    let session = SessionId::new("rejeu").unwrap();
    let (mut store, book) = Store::open(&dir).unwrap();
    store.begin_session(&session, common::T0).unwrap();
    let (saver, _acks) = Saver::spawn(store, book, || {});
    let origin = Instant::now();
    let mut tracks = Vec::new();
    const TOTAL: u32 = 90 * 60 * 50;
    for (track, rate, channels) in [(Track::Microphone, 44_100, 1), (Track::Output, 48_000, 2)] {
        let signal = |v: f32| v.to_le_bytes().repeat(rate / 50 * channels);
        let (silence, marker, forbidden) = (signal(0.0), signal(0.5), signal(1.0));
        let decoder = Mutex::new(Witness);
        let mut gate = Capture::default();
        let mut found = vec![];
        let mut count = 0;
        let intervals = if interrupt {
            vec![0..80_000, 80_250..TOTAL]
        } else {
            std::iter::once(0..TOTAL).collect()
        };
        for interval in intervals {
            let key = gate.confirm().unwrap();
            gate.ready(key, origin + PERIOD * interval.start);
            let (mut input, mut converter) = pcm::queue(rate, channels, 1).unwrap();
            let mut stream = Stream::new(
                &decoder,
                session.clone(),
                format!("c{}", interval.start),
                track,
                origin,
            );
            for n in interval.clone() {
                let t = origin + PERIOD * n;
                assert!(gate.admits(key, t..t + PERIOD, t + PERIOD));
                // Deux repères de 200 ms pour franchir le filtre des clics.
                // Le dernier reste volontairement très court et sans silence final.
                let data = if n < 10 || (TOTAL / 2..TOTAL / 2 + 10).contains(&n) || n == TOTAL - 1 {
                    &marker
                } else {
                    &silence
                };
                input.push(t + PERIOD, Some(data)).unwrap();
                let block = converter.next().unwrap().unwrap();
                assert_eq!(block.stamp.start, t);
                found.extend(stream.push(block).unwrap());
                count += 1;
            }
            let boundary = origin + PERIOD * interval.end;
            if interval.end < TOTAL {
                gate.pause(boundary);
                for i in 0..250 {
                    let t = boundary + PERIOD * i;
                    if gate.admits(key, t..t + PERIOD, t + PERIOD) {
                        input.push(t + PERIOD, Some(&forbidden)).unwrap();
                        found.extend(stream.push(converter.next().unwrap().unwrap()).unwrap());
                    }
                }
            } else {
                gate.stop(boundary);
            }
            found.extend(stream.finish().unwrap());
        }
        let positions = found.iter().map(|s| s.segment.start_ms).collect::<Vec<_>>();
        assert_eq!(positions, [0, 2_700_000, 5_399_980]);
        assert_eq!(found.last().unwrap().end_ms, 5_400_000);
        assert_eq!(count, TOTAL - if interrupt { 250 } else { 0 });
        tracks.push(positions);
        // T05 · Un lot, comme le relais du verbatim ; la réponse ne passe pas par les accusés.
        let (reply, written) = std::sync::mpsc::sync_channel(1);
        saver
            .send(Request::Voice {
                items: found,
                notes: vec![],
                reply,
            })
            .unwrap();
        let written = written.recv().unwrap();
        assert!(written.failed.is_none());
        assert_eq!(written.saved.len(), 3);
    }
    assert_eq!(tracks[0], tracks[1]);
    let (mut store, _) = saver.close();
    store.end_session(&session, common::T0 + 5_400_000).unwrap();
    drop(store);
    let (store, _) = Store::open(&dir).unwrap();
    verify_saved(&store, &session);
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let peak = status
        .lines()
        .find(|line| line.starts_with("VmHWM"))
        .unwrap_or("");
    println!(
        "90 min · pause {interrupt} · 2 pistes · 6 repères relus et prévisualisés · calcul {:?} · {peak}",
        origin.elapsed()
    );
    assert!(origin.elapsed() < Duration::from_secs(5400));
}

fn verify_saved(store: &Store, session: &SessionId) {
    let rows = store.timeline(session).unwrap();
    assert_eq!(rows.len(), 6);
    for track in [Track::Microphone, Track::Output] {
        let intervals = rows
            .iter()
            .filter(|p| p.segment.track == track)
            .map(|p| (p.segment.start_ms, p.end_ms.unwrap()))
            .collect::<Vec<_>>();
        assert_eq!(
            intervals,
            [(0, 200), (2_700_000, 2_700_200), (5_399_980, 5_400_000)]
        );
    }

    let mut selected = Selection::new(session.clone(), false);
    for (i, row) in rows.into_iter().enumerate() {
        assert_eq!(row.segment.text, "repère");
        selected
            .add(
                format!("S{i}"),
                SourceRef::Segment {
                    segment: row.segment.id,
                    revision: row.segment.revision,
                },
            )
            .unwrap();
    }
    let profile = Simulation {
        destination: "https://simulation.invalid".into(),
        model: "test".into(),
        max_input_bytes: 4096,
        micro_euros_per_kb: 0,
    };
    let preview = Preview::prepare(store, &selected, &profile).unwrap();
    assert_eq!(preview.parts().concat().matches("repère").count(), 6);
    preview.refuse();
}

#[test]
#[ignore = "90 minutes de PCM fictif, lancer en release"]
fn appel_long() {
    run(false);
    run(true);
}
