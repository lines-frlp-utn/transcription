pub fn decimate_to_16k(pcm: &[i16], sample_rate: u32) -> Vec<f32> {
    let step = (sample_rate / 16_000).max(1) as usize;
    pcm.iter()
        .step_by(step)
        .map(|sample| *sample as f32 / 32768.0)
        .collect()
}

pub fn tick_at(ranges: &[(u64, u32)], frame_index: u64) -> u64 {
    let mut left = frame_index;
    for &(start, count) in ranges {
        let count = u64::from(count);
        if left < count {
            return start + left;
        }
        left -= count;
    }
    match ranges.last() {
        None => 0,
        Some(&(start, count)) => start + u64::from(count.saturating_sub(1)),
    }
}

pub fn meeting_ms(ranges: &[(u64, u32)], seconds: f64) -> u64 {
    tick_at(ranges, (seconds * 50.0) as u64) * 20
}

pub fn merge_turns(lines: Vec<(u64, String, String)>) -> Vec<(u64, String, String)> {
    let mut merged: Vec<(u64, String, String)> = Vec::new();
    for (stamp, name, text) in lines {
        if let Some(last) = merged.last_mut() {
            if last.1 == name && stamp.saturating_sub(last.0) < 1200 {
                let joined = format!("{} {}", last.2, text);
                last.2 = joined.trim().to_string();
                continue;
            }
        }
        merged.push((stamp, name, text));
    }
    merged
}

pub fn render_transcript(lines: &[(u64, String, String)]) -> String {
    let mut ordered = lines.to_vec();
    ordered.sort_by(|left, right| left.0.cmp(&right.0));
    merge_turns(ordered)
        .iter()
        .map(|(_, name, line)| format!("{name}: {line}"))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

pub fn chunks(text: &str, limit: usize) -> Vec<String> {
    let mut rest = text.trim().to_string();
    let mut out = Vec::new();
    while !rest.is_empty() {
        if rest.chars().count() <= limit {
            out.push(rest);
            break;
        }
        let end = rest
            .char_indices()
            .nth(limit)
            .map(|(index, _)| index)
            .unwrap_or(rest.len());
        let window = &rest[..end];
        let cut = window
            .rfind('\n')
            .filter(|index| *index >= 1)
            .or_else(|| window.rfind(' ').filter(|index| *index >= 1))
            .unwrap_or(end);
        out.push(rest[..cut].trim().to_string());
        rest = rest[cut..].trim().to_string();
    }
    out
}

pub fn redact(text: &str, token: &str) -> String {
    if token.is_empty() {
        text.to_string()
    } else {
        text.replace(token, "[token]")
    }
}

pub fn marker_body(status: &str, extra: &str) -> String {
    if extra.is_empty() {
        format!("{status}\n")
    } else {
        format!("{status}\n{extra}\n")
    }
}

pub fn size_is_stable(previous: Option<u64>, size: u64) -> bool {
    previous == Some(size) && size > 44
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let ranges = [(0, 10), (100, 5)];
        assert_eq!(tick_at(&ranges, 0), 0);
        assert_eq!(tick_at(&ranges, 9), 9);
        assert_eq!(tick_at(&ranges, 10), 100);
        assert_eq!(tick_at(&ranges, 14), 104);
        assert_eq!(tick_at(&ranges, 20), 104);
        assert_eq!(tick_at(&[], 4), 0);
        assert_eq!(meeting_ms(&[(0, 1000)], 1.0), 1000);
        assert_eq!(meeting_ms(&[(10, 100)], 1.0), 1200);
    }

    #[test]
    fn render_sorts_and_merges_a_speaker_inside_the_window() {
        let text = render_transcript(&[
            (2000, "Ana".into(), "después".into()),
            (100, "Ana".into(), "hola".into()),
            (500, "Ana".into(), "qué tal".into()),
            (3000, "Luis".into(), "bien".into()),
        ]);
        assert_eq!(text, "Ana: hola qué tal\nAna: después\nLuis: bien");
    }

    #[test]
    fn merge_stops_at_1200_milliseconds() {
        let merged = merge_turns(vec![
            (0, "Ana".into(), "uno".into()),
            (1199, "Ana".into(), "dos".into()),
            (1200, "Ana".into(), "tres".into()),
        ]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].2, "uno dos");
        assert_eq!(merged[1].2, "tres");
    }

    #[test]
    fn chunks_prefer_a_break_and_count_characters() {
        let broken = format!("{}\n{}", "a".repeat(10), "b".repeat(10));
        assert_eq!(chunks(&broken, 12), vec!["a".repeat(10), "b".repeat(10)]);
        let spaced = format!("{} {}", "a".repeat(10), "b".repeat(10));
        assert_eq!(chunks(&spaced, 12), vec!["a".repeat(10), "b".repeat(10)]);
        assert_eq!(
            chunks(&"á".repeat(5), 3),
            vec!["ááá".to_string(), "áá".to_string()]
        );
        assert_eq!(chunks("  hola  ", 2000), vec!["hola".to_string()]);
    }

    #[test]
    fn redact_and_marker_and_stable_size() {
        assert_eq!(redact("token y token", "token"), "[token] y [token]");
        assert_eq!(redact("hola", ""), "hola");
        assert_eq!(marker_body("publicado", ""), "publicado\n");
        assert_eq!(marker_body("publicado", "12 13"), "publicado\n12 13\n");
        assert!(!size_is_stable(None, 100));
        assert!(!size_is_stable(Some(100), 101));
        assert!(!size_is_stable(Some(40), 40));
        assert!(size_is_stable(Some(45), 45));
    }
}
