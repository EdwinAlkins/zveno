//! Positions par piste avant conversion du PCM flottant de PulseAudio.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Track {
    Microphone,
    Monitor,
}

impl Track {
    // Format demandé par le prototype à 48 kHz.
    pub(super) fn channels(self) -> usize {
        match self {
            Self::Microphone => 1,
            Self::Monitor => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Fragment<'a> {
    Samples(&'a [f32]),
    Hole { bytes: usize },
}

#[derive(Debug, PartialEq)]
pub struct Block<'a> {
    pub track: Track,
    pub first_frame: u64,
    pub frame_count: u64,
    pub fragment: Fragment<'a>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CaptureError {
    Stopped,
    InvalidFrameSize,
    PositionOverflow,
}

#[derive(Default)]
pub struct Capture {
    microphone_frame: u64,
    monitor_frame: u64,
    stopped: bool,
}

impl Capture {
    /// L'emprunt des échantillons reste limité à la durée du tampon d'entrée.
    pub fn accept<'a>(
        &mut self,
        track: Track,
        fragment: Fragment<'a>,
    ) -> Result<Block<'a>, CaptureError> {
        if self.stopped {
            return Err(CaptureError::Stopped);
        }
        let bytes = match fragment {
            Fragment::Samples(samples) => size_of_val(samples),
            Fragment::Hole { bytes } => bytes,
        };
        let frame_bytes = track.channels() * size_of::<f32>();
        if bytes == 0 || !bytes.is_multiple_of(frame_bytes) {
            return Err(CaptureError::InvalidFrameSize);
        }

        let position = match track {
            Track::Microphone => &mut self.microphone_frame,
            Track::Monitor => &mut self.monitor_frame,
        };
        let first_frame = *position;
        let frame_count = (bytes / frame_bytes) as u64;
        *position = first_frame
            .checked_add(frame_count)
            .ok_or(CaptureError::PositionOverflow)?;
        Ok(Block {
            track,
            first_frame,
            frame_count,
            fragment,
        })
    }

    pub fn stop(&mut self) {
        self.stopped = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Fragment::{Hole, Samples};
    use Track::{Microphone, Monitor};

    #[test]
    fn interleaved_tracks_keep_separate_positions_and_signals() {
        let mut capture = Capture::default();
        let voice = Samples(&[0.25, -0.25, 0.25]);
        let remote = Samples(&[0.5, 0.75, -0.5, -0.75]);
        let mic = capture.accept(Microphone, voice).unwrap();
        let out = capture.accept(Monitor, remote).unwrap();
        assert_eq!(
            (mic.track, mic.first_frame, mic.fragment),
            (Microphone, 0, voice)
        );
        assert_eq!(
            (out.track, out.first_frame, out.fragment),
            (Monitor, 0, remote)
        );
        assert_eq!(capture.accept(Monitor, remote).unwrap().first_frame, 2);
        assert_eq!(capture.accept(Microphone, voice).unwrap().first_frame, 3);
    }

    #[test]
    fn hole_advances_only_its_track_without_creating_silence() {
        let mut capture = Capture::default();
        let silence = Samples(&[0.0, 0.0]);
        assert_eq!(capture.accept(Monitor, silence).unwrap().fragment, silence);
        let gap = capture.accept(Monitor, Hole { bytes: 24 }).unwrap();
        assert_eq!(gap.fragment, Hole { bytes: 24 });
        assert_eq!((gap.first_frame, gap.frame_count), (1, 3));
        assert_eq!(capture.accept(Monitor, silence).unwrap().first_frame, 4);
        assert_eq!(capture.accept(Microphone, silence).unwrap().first_frame, 0);
    }

    #[test]
    fn invalid_fragments_do_not_shift_the_next_block() {
        let mut capture = Capture::default();
        for fragment in [Samples(&[]), Samples(&[1.0]), Hole { bytes: 7 }] {
            assert_eq!(
                capture.accept(Monitor, fragment),
                Err(CaptureError::InvalidFrameSize)
            );
        }
        assert_eq!(
            capture
                .accept(Monitor, Samples(&[1.0, 0.0]))
                .unwrap()
                .first_frame,
            0
        );
    }

    #[test]
    fn stop_rejects_late_fragments_on_both_tracks() {
        let mut capture = Capture::default();
        capture.accept(Microphone, Samples(&[0.25])).unwrap();
        capture.stop();
        capture.stop();
        for track in [Microphone, Monitor] {
            assert_eq!(
                capture.accept(track, Samples(&[0.5, 0.5])),
                Err(CaptureError::Stopped)
            );
        }
    }
}
