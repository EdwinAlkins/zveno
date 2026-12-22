//! Lecteur PCM commun au banc P02 et à la capture A02. Pas de repli sur la source par défaut.

use carnet_core::t;
use std::io::{self, Read};
use std::process::{Child, ChildStderr, ChildStdout, Command, Stdio};

use crate::process::{Priority, spawn};

pub const SAMPLE_RATE: u64 = 48_000;
pub const FRAMES_PER_BLOCK: usize = (SAMPLE_RATE / 50) as usize;

/// La destruction du propriétaire ferme le flux, même si le second lecteur n'a pas démarré.
pub struct Stream(Child);

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Stream {
    pub fn open(name: &str, channels: usize) -> io::Result<(Self, ChildStdout, ChildStderr)> {
        let mut command = Command::new("parec");
        command
            .env("LC_ALL", "C")
            .args([
                "--verbose",
                "--raw",
                "--format=float32le",
                "--latency-msec=50",
            ])
            .arg(format!("--rate={SAMPLE_RATE}"))
            .arg(format!("--channels={channels}"))
            .arg(format!("--device={name}"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // Un moniteur suspendu n'écrit rien : sans supervision, parec survivrait au carnet.
        let mut stream = Self(spawn(command, Priority::Live)?);
        let pcm = stream.0.stdout.take().unwrap();
        let log = stream.0.stderr.take().unwrap();
        Ok((stream, pcm, log))
    }
}

/// En locale C, le diagnostic de connexion doit confirmer à la fois le nom et l'index.
pub fn diagnostic(line: &str, name: &str, index: u32) -> Option<Result<(), &'static str>> {
    if line.contains("Stream moved to device") || line.contains("Stream overrun") {
        return Some(Err(t!(
            "flux déplacé ou perte signalée par le serveur",
            "stream moved or loss reported by the server"
        )));
    }
    let (_, device) = line.split_once("Connected to device ")?;
    if device.starts_with(&format!("{name} (index: {index},")) {
        Some(Ok(()))
    } else {
        Some(Err(t!(
            "la cible ouverte diffère de la sélection",
            "the opened target differs from the selection"
        )))
    }
}

/// Un seul bloc de 20 ms, réutilisé après chaque appel, y compris en lecture partielle.
pub fn read_blocks(mut reader: impl Read, channels: usize, mut consume: impl FnMut(&[u8]) -> bool) {
    let mut buffer = vec![0; FRAMES_PER_BLOCK * channels * size_of::<f32>()];
    while reader.read_exact(&mut buffer).is_ok() {
        if !consume(&buffer) {
            break;
        }
    }
}

pub fn peak(buffer: &[u8]) -> Option<f32> {
    let mut peak = 0.0_f32;
    for &bytes in buffer.as_chunks::<4>().0 {
        let value = f32::from_le_bytes(bytes);
        if !value.is_finite() {
            return None;
        }
        peak = peak.max(value.abs());
    }
    Some(peak)
}
