//! Banc : `banc MICRO.pcm JOUÉ.pcm SORTIE.pcm`, i16 mono à 16 kHz, son joué déjà aligné sur son écho.
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let read = |p: &str| -> Vec<i16> {
        let bytes = std::fs::read(p).expect("lecture");
        bytes
            .as_chunks()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b))
            .collect()
    };
    let (mic, played) = (read(&args[1]), read(&args[2]));
    let mut canceller = zveno_dtln::Canceller::default();
    let start = std::time::Instant::now();
    let mut worst = std::time::Duration::ZERO;
    let mut bytes = Vec::new();
    for (m, p) in mic
        .as_chunks::<320>()
        .0
        .iter()
        .zip(played.as_chunks::<320>().0)
    {
        let mut out = [0; 320];
        let one = std::time::Instant::now();
        canceller.process(m, p, &mut out);
        worst = worst.max(one.elapsed());
        bytes.extend(out.iter().flat_map(|s| s.to_le_bytes()));
    }
    let seconds = mic.len() as f32 / 16_000.;
    println!(
        "{:.2?} pour {seconds:.1} s, pire bloc {worst:.2?}",
        start.elapsed()
    );
    std::fs::write(&args[3], bytes).expect("écriture");
}
