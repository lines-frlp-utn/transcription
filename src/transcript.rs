use crate::manifest::Range;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub at_ms: u64,
    pub speaker: String,
    pub text: String,
}

const MERGE_WINDOW_MS: u64 = 1200;
const FRAME_MS: u64 = 20;

pub fn decimate_to_16k(pcm: &[i16], sample_rate: u32) -> Vec<f32> {
    let step = (sample_rate / 16_000).max(1) as usize;
    pcm.iter()
        .step_by(step)
        .map(|sample| f32::from(*sample) / 32768.0)
        .collect()
}

pub fn tick_at(ranges: &[Range], frame_index: u64) -> u64 {
    let mut left = frame_index;
    for range in ranges {
        let count = u64::from(range.frames);
        if left < count {
            return range.start + left;
        }
        left -= count;
    }
    match ranges.last() {
        None => 0,
        Some(range) => range.start + u64::from(range.frames.saturating_sub(1)),
    }
}

pub fn meeting_ms(ranges: &[Range], seconds: f64) -> u64 {
    tick_at(ranges, (seconds * 1000.0 / FRAME_MS as f64) as u64) * FRAME_MS
}

pub fn merge_turns(lines: Vec<Line>) -> Vec<Line> {
    let mut merged: Vec<Line> = Vec::new();
    for line in lines {
        if let Some(last) = merged.last_mut() {
            if last.speaker == line.speaker
                && line.at_ms.saturating_sub(last.at_ms) < MERGE_WINDOW_MS
            {
                last.text = format!("{} {}", last.text, line.text).trim().to_string();
                continue;
            }
        }
        merged.push(line);
    }
    merged
}

pub fn render_transcript(lines: &[Line]) -> String {
    let mut ordered = lines.to_vec();
    ordered.sort_by_key(|line| line.at_ms);
    merge_turns(ordered)
        .iter()
        .map(|line| format!("{}: {}", line.speaker, line.text))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(at_ms: u64, speaker: &str, text: &str) -> Line {
        Line {
            at_ms,
            speaker: speaker.into(),
            text: text.into(),
        }
    }

    fn ranges(pairs: &[(u64, u32)]) -> Vec<Range> {
        pairs.iter().copied().map(Range::from).collect()
    }

    #[test]
    fn decimate_keeps_every_third_sample_at_48k() {
        let pcm = [0, 1, 2, 3, 4, 5];
        let audio = decimate_to_16k(&pcm, 48_000);
        assert_eq!(audio, vec![0.0, 3.0 / 32768.0]);
    }

    #[test]
    fn decimate_keeps_16k_audio() {
        let pcm = [32767, -32768];
        let audio = decimate_to_16k(&pcm, 16_000);
        assert_eq!(audio.len(), 2);
        assert!((audio[0] - 32767.0 / 32768.0).abs() < 0.0001);
    }

    #[test]
    fn tick_maps_concatenated_frames_back_to_the_meeting() {
        let split = ranges(&[(0, 10), (100, 5)]);
        assert_eq!(tick_at(&split, 0), 0);
        assert_eq!(tick_at(&split, 9), 9);
        assert_eq!(tick_at(&split, 10), 100);
        assert_eq!(tick_at(&split, 14), 104);
        assert_eq!(tick_at(&split, 20), 104);
        assert_eq!(tick_at(&[], 4), 0);
        assert_eq!(meeting_ms(&ranges(&[(0, 1000)]), 1.0), 1000);
        assert_eq!(meeting_ms(&ranges(&[(10, 100)]), 1.0), 1200);
    }

    #[test]
    fn render_sorts_and_merges_a_speaker_inside_the_window() {
        let text = render_transcript(&[
            line(2000, "Ana", "después"),
            line(100, "Ana", "hola"),
            line(500, "Ana", "qué tal"),
            line(3000, "Luis", "bien"),
        ]);
        assert_eq!(text, "Ana: hola qué tal\nAna: después\nLuis: bien");
    }

    #[test]
    fn merge_stops_at_1200_milliseconds() {
        let merged = merge_turns(vec![
            line(0, "Ana", "uno"),
            line(1199, "Ana", "dos"),
            line(1200, "Ana", "tres"),
        ]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].text, "uno dos");
        assert_eq!(merged[1].text, "tres");
    }

    #[test]
    fn another_speaker_breaks_the_merge() {
        let merged = merge_turns(vec![
            line(0, "Ana", "uno"),
            line(100, "Luis", "dos"),
            line(200, "Ana", "tres"),
        ]);
        assert_eq!(merged.len(), 3);
    }
}
