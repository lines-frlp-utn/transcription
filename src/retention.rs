use std::time::Duration;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Manifest,
    Track,
    Unfinished,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeetingFile {
    pub started: u64,
    pub kind: Kind,
}

pub fn classify(name: &str) -> Option<MeetingFile> {
    let (hidden, rest) = match name.strip_prefix('.') {
        Some(rest) => (true, rest),
        None => (false, name),
    };
    let rest = rest.strip_prefix("reunion-")?;
    let digits = rest.find(|c: char| !c.is_ascii_digit())?;
    let started = rest[..digits].parse().ok()?;
    let tail = &rest[digits..];
    let kind = if hidden {
        if tail.ends_with(".part") || tail.ends_with(".tmp") {
            Kind::Unfinished
        } else {
            return None;
        }
    } else if tail == ".json" {
        Kind::Manifest
    } else if tail.starts_with('-') && tail.ends_with(".wav") {
        Kind::Track
    } else {
        return None;
    };
    Some(MeetingFile { started, kind })
}

pub fn expired(started: u64, now: u64, keep_days: u64) -> bool {
    let keep = DAY.as_secs().saturating_mul(keep_days);
    now.saturating_sub(started) > keep
}

pub fn transcript_started(name: &str) -> Option<u64> {
    let stem = name.strip_suffix(".json.txt")?;
    match classify(&format!("{stem}.json")) {
        Some(MeetingFile {
            started,
            kind: Kind::Manifest,
        }) => Some(started),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_what_the_bot_writes() {
        assert_eq!(
            classify("reunion-100.json"),
            Some(MeetingFile {
                started: 100,
                kind: Kind::Manifest
            })
        );
        assert_eq!(
            classify("reunion-100-77.wav"),
            Some(MeetingFile {
                started: 100,
                kind: Kind::Track
            })
        );
        assert_eq!(
            classify(".reunion-100-77.wav.part"),
            Some(MeetingFile {
                started: 100,
                kind: Kind::Unfinished
            })
        );
        assert_eq!(
            classify(".reunion-100.json.tmp"),
            Some(MeetingFile {
                started: 100,
                kind: Kind::Unfinished
            })
        );
    }

    #[test]
    fn leaves_other_files_alone() {
        assert_eq!(classify("notas.txt"), None);
        assert_eq!(classify("reunion-.json"), None);
        assert_eq!(classify("reunion-100.txt"), None);
        assert_eq!(classify(".reunion-100.json"), None);
        assert_eq!(classify("reunion-100-77.wav.bak"), None);
    }

    #[test]
    fn expires_only_after_the_window() {
        let day = 86_400;
        assert!(!expired(0, 30 * day, 30));
        assert!(expired(0, 30 * day + 1, 30));
        assert!(!expired(100, 50, 30));
    }

    #[test]
    fn finds_the_meeting_of_a_published_transcript() {
        assert_eq!(transcript_started("reunion-100.json.txt"), Some(100));
        assert_eq!(transcript_started("standup.txt"), None);
        assert_eq!(transcript_started("reunion-100.json.posted"), None);
    }
}
