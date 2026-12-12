use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "(u64, u32)", into = "(u64, u32)")]
pub struct Range {
    pub start: u64,
    pub frames: u32,
}

impl From<(u64, u32)> for Range {
    fn from((start, frames): (u64, u32)) -> Self {
        Self { start, frames }
    }
}

impl From<Range> for (u64, u32) {
    fn from(range: Range) -> Self {
        (range.start, range.frames)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Speaker {
    #[serde(default)]
    pub name: String,
    pub wav: String,
    #[serde(default)]
    pub ranges: Vec<Range>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub speakers: Vec<Speaker>,
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(text)
    }

    pub fn write_atomic(&self, dir: &Path, started: u64) -> io::Result<PathBuf> {
        let path = dir.join(manifest_name(started));
        let tmp = dir.join(format!(".{}.tmp", manifest_name(started)));
        let mut file = File::create(&tmp)?;
        serde_json::to_writer(&mut file, self)?;
        file.flush()?;
        file.sync_all()?;
        fs::rename(&tmp, &path)?;
        Ok(path)
    }
}

pub fn manifest_name(started: u64) -> String {
    format!("reunion-{started}.json")
}

pub fn wav_name(started: u64, ssrc: u32) -> String {
    format!("reunion-{started}-{ssrc}.wav")
}

pub fn is_manifest_name(name: &str) -> bool {
    name.starts_with("reunion-") && name.ends_with(".json")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Published(Vec<String>),
    Empty,
    Failed,
}

impl Outcome {
    pub fn settles(body: &str) -> bool {
        matches!(body.lines().next(), Some("publicado" | "vacio"))
    }

    pub fn body(&self) -> String {
        match self {
            Outcome::Published(ids) if ids.is_empty() => "publicado\n".to_string(),
            Outcome::Published(ids) => format!("publicado\n{}\n", ids.join(" ")),
            Outcome::Empty => "vacio\n".to_string(),
            Outcome::Failed => "falló\n".to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_manifest_the_old_bot_wrote() {
        let text = r#"{"speakers":[{"name":"Ana \"la jefa\"","wav":"reunion-1-7.wav","ranges":[[0,10],[100,5]]}]}"#;
        let manifest = Manifest::parse(text).expect("manifiesto");
        assert_eq!(manifest.speakers[0].name, "Ana \"la jefa\"");
        assert_eq!(
            manifest.speakers[0].ranges,
            vec![
                Range {
                    start: 0,
                    frames: 10
                },
                Range {
                    start: 100,
                    frames: 5
                }
            ]
        );
    }

    #[test]
    fn name_and_ranges_are_optional_but_wav_is_not() {
        let manifest = Manifest::parse(r#"{"speakers":[{"wav":"a.wav"}]}"#).expect("manifiesto");
        assert_eq!(manifest.speakers[0].name, "");
        assert!(manifest.speakers[0].ranges.is_empty());
        assert!(Manifest::parse(r#"{"speakers":[{"name":"Ana"}]}"#).is_err());
        assert!(Manifest::parse(r#"{"speakers":[{"wav":"a.wav","ranges":[[1]]}]}"#).is_err());
        assert!(Manifest::parse(r#"{"speakers":[{"wav":"a.wav","ranges":[[1,-2]]}]}"#).is_err());
    }

    #[test]
    fn write_atomic_round_trips_and_leaves_no_temporary_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let manifest = Manifest {
            speakers: vec![Speaker {
                name: "Luis\n\u{1}".into(),
                wav: wav_name(42, 7),
                ranges: vec![Range {
                    start: 3,
                    frames: 2,
                }],
            }],
        };
        let path = manifest.write_atomic(dir.path(), 42).expect("escribe");
        assert_eq!(path.file_name().unwrap(), "reunion-42.json");
        let back = Manifest::parse(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(back, manifest);
        let names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, vec!["reunion-42.json"]);
    }

    #[test]
    fn only_meeting_json_files_are_manifests() {
        assert!(is_manifest_name("reunion-1.json"));
        assert!(!is_manifest_name("reunion-1-2.wav"));
        assert!(!is_manifest_name(".reunion-1.json.tmp"));
        assert!(!is_manifest_name("otra.json"));
    }

    #[test]
    fn outcome_bodies_keep_the_marker_format() {
        assert_eq!(
            Outcome::Published(vec!["12".into(), "13".into()]).body(),
            "publicado\n12 13\n"
        );
        assert_eq!(Outcome::Published(vec![]).body(), "publicado\n");
        assert_eq!(Outcome::Empty.body(), "vacio\n");
        assert_eq!(Outcome::Failed.body(), "falló\n");
        assert!(Outcome::settles(
            &Outcome::Published(vec!["1".into()]).body()
        ));
        assert!(Outcome::settles(&Outcome::Empty.body()));
        assert!(!Outcome::settles(&Outcome::Failed.body()));
        assert!(!Outcome::settles(""));
    }
}
