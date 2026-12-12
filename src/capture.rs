use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, BufWriter};
use std::path::{Path, PathBuf};

use hound::{SampleFormat, WavSpec, WavWriter};

use crate::manifest::{wav_name, Range};

pub const SAMPLE_RATE: u32 = 48_000;
pub const FRAME_SAMPLES: usize = SAMPLE_RATE as usize / 50;
const FLUSH_EVERY_FRAMES: u32 = 500;

pub type Frame = [i16; FRAME_SAMPLES];

pub fn frame_from_pcm(pcm: &[i16]) -> Option<Frame> {
    if pcm.is_empty() {
        return None;
    }
    let mut frame = [0i16; FRAME_SAMPLES];
    let stereo =
        pcm.len() == FRAME_SAMPLES * 2 || (pcm.len().is_multiple_of(2) && channels_match(pcm));
    let samples = pcm.iter().step_by(if stereo { 2 } else { 1 });
    for (slot, sample) in frame.iter_mut().zip(samples) {
        *slot = *sample;
    }
    if frame.iter().all(|sample| *sample == 0) {
        return None;
    }
    Some(frame)
}

fn channels_match(pcm: &[i16]) -> bool {
    pcm.as_chunks::<2>()
        .0
        .iter()
        .all(|[left, right]| left == right)
}

struct Track {
    writer: WavWriter<BufWriter<File>>,
    part: PathBuf,
    wav: String,
    ranges: Vec<Range>,
    unflushed: u32,
}

impl Track {
    fn open(dir: &Path, started: u64, ssrc: u32) -> io::Result<Self> {
        let wav = wav_name(started, ssrc);
        let part = dir.join(format!(".{wav}.part"));
        let spec = WavSpec {
            channels: 1,
            sample_rate: SAMPLE_RATE,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        let writer = WavWriter::create(&part, spec).map_err(io::Error::other)?;
        Ok(Self {
            writer,
            part,
            wav,
            ranges: Vec::new(),
            unflushed: 0,
        })
    }

    fn push(&mut self, tick: u64, frame: &Frame) -> io::Result<()> {
        match self.ranges.last_mut() {
            Some(range) if range.start + u64::from(range.frames) == tick => range.frames += 1,
            _ => self.ranges.push(Range {
                start: tick,
                frames: 1,
            }),
        }
        for sample in frame {
            self.writer
                .write_sample(*sample)
                .map_err(io::Error::other)?;
        }
        self.unflushed += 1;
        if self.unflushed >= FLUSH_EVERY_FRAMES {
            self.writer.flush().map_err(io::Error::other)?;
            self.unflushed = 0;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FinishedTrack {
    pub ssrc: u32,
    pub user_id: Option<u64>,
    pub wav: String,
    pub ranges: Vec<Range>,
    pub seconds: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Finished {
    pub started: u64,
    pub silent_ticks: u64,
    pub tracks: Vec<FinishedTrack>,
    pub lost: Vec<String>,
}

pub struct Recording {
    dir: PathBuf,
    started: u64,
    tick: u64,
    silent_ticks: u64,
    users: HashMap<u32, u64>,
    tracks: HashMap<u32, Track>,
    pub write_errors: u64,
}

impl Recording {
    pub fn new(dir: PathBuf, started: u64) -> Self {
        Self {
            dir,
            started,
            tick: 0,
            silent_ticks: 0,
            users: HashMap::new(),
            tracks: HashMap::new(),
            write_errors: 0,
        }
    }

    pub fn identify(&mut self, ssrc: u32, user_id: u64) -> bool {
        self.users.insert(ssrc, user_id) != Some(user_id)
    }

    pub fn heard(&self) -> bool {
        !self.tracks.is_empty()
    }

    pub fn tick<'a>(
        &mut self,
        voices: impl IntoIterator<Item = (u32, &'a [i16])>,
    ) -> io::Result<bool> {
        let now = self.tick;
        self.tick += 1;
        let mut stored = false;
        for (ssrc, pcm) in voices {
            let Some(frame) = frame_from_pcm(pcm) else {
                continue;
            };
            let track = match self.tracks.entry(ssrc) {
                std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    entry.insert(Track::open(&self.dir, self.started, ssrc)?)
                }
            };
            track.push(now, &frame)?;
            stored = true;
        }
        if !stored {
            self.silent_ticks += 1;
        }
        Ok(stored)
    }

    pub fn finish(self) -> Finished {
        let mut tracks: Vec<_> = self.tracks.into_iter().collect();
        tracks.sort_by_key(|(ssrc, _)| *ssrc);
        let mut finished = Vec::new();
        let mut lost = Vec::new();
        for (ssrc, track) in tracks {
            let samples = track.writer.len();
            let closed = track
                .writer
                .finalize()
                .map_err(io::Error::other)
                .and_then(|()| fs::rename(&track.part, self.dir.join(&track.wav)));
            if let Err(err) = closed {
                lost.push(format!("{}: {err}", track.part.display()));
                continue;
            }
            finished.push(FinishedTrack {
                ssrc,
                user_id: self.users.get(&ssrc).copied(),
                wav: track.wav,
                ranges: track.ranges,
                seconds: samples as f32 / SAMPLE_RATE as f32,
            });
        }
        Finished {
            started: self.started,
            silent_ticks: self.silent_ticks,
            tracks: finished,
            lost,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(value: i16) -> Vec<i16> {
        vec![value; FRAME_SAMPLES * 2]
    }

    #[test]
    fn interleaved_stereo_becomes_one_channel() {
        let mut pcm = Vec::new();
        for index in 0..FRAME_SAMPLES as i16 {
            pcm.push(index);
            pcm.push(-index);
        }
        let frame = frame_from_pcm(&pcm).expect("frame");
        assert_eq!(frame[3], 3);
        assert_eq!(frame[FRAME_SAMPLES - 1], FRAME_SAMPLES as i16 - 1);
    }

    #[test]
    fn short_mono_is_padded_and_silence_is_dropped() {
        let frame = frame_from_pcm(&[1, 2, 3]).expect("frame");
        assert_eq!(&frame[..4], &[1, 2, 3, 0]);
        assert_eq!(frame_from_pcm(&[]), None);
        assert_eq!(frame_from_pcm(&[0; FRAME_SAMPLES * 2]), None);
    }

    #[test]
    fn records_each_speaker_to_its_own_wav_with_meeting_ranges() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut recording = Recording::new(dir.path().to_path_buf(), 1000);
        assert!(recording.identify(7, 42));
        assert!(!recording.identify(7, 42));
        let ana = tone(100);
        let luis = tone(200);
        assert!(recording.tick([(7, ana.as_slice())]).unwrap());
        assert!(recording
            .tick([(7, ana.as_slice()), (9, luis.as_slice())])
            .unwrap());
        assert!(!recording.tick([]).unwrap());
        assert!(recording.tick([(7, ana.as_slice())]).unwrap());
        assert!(recording.heard());
        let hidden = fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(hidden, 2);

        let finished = recording.finish();
        assert!(finished.lost.is_empty());
        assert_eq!(finished.started, 1000);
        assert_eq!(finished.silent_ticks, 1);
        assert_eq!(finished.tracks.len(), 2);
        let first = &finished.tracks[0];
        assert_eq!(first.ssrc, 7);
        assert_eq!(first.user_id, Some(42));
        assert_eq!(first.wav, "reunion-1000-7.wav");
        assert_eq!(first.ranges, vec![Range::from((0, 2)), Range::from((3, 1))]);
        assert!((first.seconds - 0.06).abs() < 0.0001);
        assert_eq!(finished.tracks[1].user_id, None);
        assert_eq!(finished.tracks[1].ranges, vec![Range::from((1, 1))]);

        let reader = hound::WavReader::open(dir.path().join("reunion-1000-7.wav")).unwrap();
        assert_eq!(reader.spec().sample_rate, SAMPLE_RATE);
        assert_eq!(reader.len() as usize, FRAME_SAMPLES * 3);
        assert!(!dir.path().join(".reunion-1000-7.wav.part").exists());
    }

    #[test]
    fn a_track_that_cannot_be_closed_does_not_lose_the_others() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut recording = Recording::new(dir.path().to_path_buf(), 9);
        let voice = tone(50);
        recording
            .tick([(1, voice.as_slice()), (2, voice.as_slice())])
            .unwrap();
        fs::create_dir(dir.path().join("reunion-9-1.wav")).unwrap();
        fs::write(dir.path().join("reunion-9-1.wav").join("ocupa"), "x").unwrap();
        let finished = recording.finish();
        assert_eq!(finished.lost.len(), 1);
        assert_eq!(finished.tracks.len(), 1);
        assert_eq!(finished.tracks[0].ssrc, 2);
        assert!(dir.path().join("reunion-9-2.wav").is_file());
    }

    #[test]
    fn a_silent_meeting_finishes_without_tracks() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut recording = Recording::new(dir.path().to_path_buf(), 5);
        let silence = vec![0i16; FRAME_SAMPLES * 2];
        assert!(!recording.tick([(1, silence.as_slice())]).unwrap());
        assert!(!recording.heard());
        let finished = recording.finish();
        assert!(finished.tracks.is_empty());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
