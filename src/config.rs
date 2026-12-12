use std::env;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const DEFAULT_RETENTION_DAYS: u64 = 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    Missing(&'static str),
    NotANumber(&'static str),
    Invalid(&'static str),
    NoHome,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Missing(name) => write!(f, "falta {name}"),
            ConfigError::NotANumber(name) => write!(f, "{name} no es un número"),
            ConfigError::Invalid(name) => write!(f, "{name} no es válido"),
            ConfigError::NoHome => write!(f, "falta HOME"),
        }
    }
}

impl std::error::Error for ConfigError {}

pub trait Source {
    fn get(&self, name: &str) -> Option<String>;
}

pub struct Process;

impl Source for Process {
    fn get(&self, name: &str) -> Option<String> {
        env::var(name).ok().filter(|value| !value.is_empty())
    }
}

impl Source for [(&str, &str)] {
    fn get(&self, name: &str) -> Option<String> {
        self.iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.to_string())
            .filter(|value| !value.is_empty())
    }
}

pub fn parse_env_file(text: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        pairs.push((key.to_string(), unquote(value.trim()).to_string()));
    }
    pairs
}

fn unquote(value: &str) -> &str {
    for quote in ['"', '\''] {
        if let Some(inner) = value
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote))
        {
            return inner;
        }
    }
    value
}

pub fn env_files(source: &(impl Source + ?Sized)) -> Vec<PathBuf> {
    let mut files = Vec::new();
    if let Some(explicit) = source.get("ENV_FILE") {
        files.push(PathBuf::from(explicit));
    }
    if let Some(home) = source.get("HOME") {
        files.push(Path::new(&home).join(".config/transcription/discord.env"));
    }
    files.push(PathBuf::from("discord.env"));
    files
}

pub fn load_env_files() {
    for path in env_files(&Process) {
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        for (key, value) in parse_env_file(&text) {
            if env::var_os(&key).is_none() {
                env::set_var(key, value);
            }
        }
    }
}

pub fn required(
    source: &(impl Source + ?Sized),
    name: &'static str,
) -> Result<String, ConfigError> {
    source.get(name).ok_or(ConfigError::Missing(name))
}

pub fn required_id(
    source: &(impl Source + ?Sized),
    name: &'static str,
) -> Result<u64, ConfigError> {
    required(source, name)?
        .trim()
        .parse()
        .ok()
        .filter(|id| *id != 0)
        .ok_or(ConfigError::NotANumber(name))
}

fn home(source: &(impl Source + ?Sized)) -> Result<PathBuf, ConfigError> {
    source
        .get("HOME")
        .map(PathBuf::from)
        .ok_or(ConfigError::NoHome)
}

pub fn recordings_dir(source: &(impl Source + ?Sized)) -> Result<PathBuf, ConfigError> {
    match source.get("RECORDINGS_DIR") {
        Some(path) => Ok(PathBuf::from(path)),
        None => Ok(home(source)?.join("transcription/recordings")),
    }
}

pub fn posted_dir(source: &(impl Source + ?Sized)) -> Result<PathBuf, ConfigError> {
    match source.get("POSTED_DIR") {
        Some(path) => Ok(PathBuf::from(path)),
        None => Ok(home(source)?.join("transcription/posted")),
    }
}

pub fn cache_dir(source: &(impl Source + ?Sized)) -> Result<PathBuf, ConfigError> {
    let base = match source.get("XDG_CACHE_HOME") {
        Some(path) => PathBuf::from(path),
        None => home(source)?.join(".cache"),
    };
    Ok(base.join("transcription"))
}

pub fn retention_days(source: &(impl Source + ?Sized)) -> Result<Option<u64>, ConfigError> {
    let days = match source.get("RETENTION_DAYS") {
        Some(value) => value
            .trim()
            .parse::<u64>()
            .map_err(|_| ConfigError::NotANumber("RETENTION_DAYS"))?,
        None => DEFAULT_RETENTION_DAYS,
    };
    Ok((days > 0).then_some(days))
}

pub fn seconds(
    source: &(impl Source + ?Sized),
    name: &'static str,
    default: Duration,
) -> Result<Duration, ConfigError> {
    match source.get(name) {
        Some(value) => value
            .trim()
            .parse::<u64>()
            .map(Duration::from_secs)
            .map_err(|_| ConfigError::NotANumber(name)),
        None => Ok(default),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_file_skips_comments_and_strips_quotes() {
        let text =
            "# token\n\nDISCORD_TOKEN=\"abc=def\"\nexport A='x'\nB = y \nsin_igual\n=vacio\n";
        assert_eq!(
            parse_env_file(text),
            vec![
                ("DISCORD_TOKEN".to_string(), "abc=def".to_string()),
                ("A".to_string(), "x".to_string()),
                ("B".to_string(), "y".to_string()),
            ]
        );
    }

    #[test]
    fn both_binaries_look_in_the_same_places() {
        let source: &[(&str, &str)] = &[("ENV_FILE", "/x.env"), ("HOME", "/home/ana")];
        assert_eq!(
            env_files(source),
            vec![
                PathBuf::from("/x.env"),
                PathBuf::from("/home/ana/.config/transcription/discord.env"),
                PathBuf::from("discord.env"),
            ]
        );
    }

    #[test]
    fn directories_default_under_home() {
        let source: &[(&str, &str)] = &[("HOME", "/home/ana")];
        assert_eq!(
            recordings_dir(source).unwrap(),
            PathBuf::from("/home/ana/transcription/recordings")
        );
        assert_eq!(
            posted_dir(source).unwrap(),
            PathBuf::from("/home/ana/transcription/posted")
        );
        assert_eq!(
            cache_dir(source).unwrap(),
            PathBuf::from("/home/ana/.cache/transcription")
        );
        let empty: &[(&str, &str)] = &[];
        assert_eq!(recordings_dir(empty), Err(ConfigError::NoHome));
        let set: &[(&str, &str)] = &[("RECORDINGS_DIR", "/r")];
        assert_eq!(recordings_dir(set).unwrap(), PathBuf::from("/r"));
    }

    #[test]
    fn ids_must_be_positive_numbers() {
        let source: &[(&str, &str)] = &[("A", "123"), ("B", "abc"), ("C", "0")];
        assert_eq!(required_id(source, "A"), Ok(123));
        assert_eq!(required_id(source, "B"), Err(ConfigError::NotANumber("B")));
        assert_eq!(required_id(source, "C"), Err(ConfigError::NotANumber("C")));
        assert_eq!(required_id(source, "D"), Err(ConfigError::Missing("D")));
    }

    #[test]
    fn retention_defaults_to_thirty_days_and_zero_keeps_everything() {
        let empty: &[(&str, &str)] = &[];
        assert_eq!(retention_days(empty), Ok(Some(30)));
        let off: &[(&str, &str)] = &[("RETENTION_DAYS", "0")];
        assert_eq!(retention_days(off), Ok(None));
        let bad: &[(&str, &str)] = &[("RETENTION_DAYS", "una semana")];
        assert!(retention_days(bad).is_err());
    }

    #[test]
    fn seconds_fall_back_to_the_default() {
        let source: &[(&str, &str)] = &[("A", "5"), ("B", "medio minuto")];
        let default = Duration::from_secs(30);
        assert_eq!(seconds(source, "A", default), Ok(Duration::from_secs(5)));
        assert_eq!(seconds(source, "C", default), Ok(default));
        assert_eq!(
            seconds(source, "B", default),
            Err(ConfigError::NotANumber("B"))
        );
    }
}
