use std::time::Duration;

pub const DISCORD_ATTEMPTS: u32 = 4;
pub const MEETING_ATTEMPTS: u32 = 5;
pub const TURNO_ATTEMPTS: u32 = 6;
const MAX_RATE_LIMIT_WAIT: Duration = Duration::from_secs(60);
const FIRST_MEETING_RETRY: Duration = Duration::from_secs(30);

pub fn discord_delay(
    status: Option<u16>,
    retry_after: Option<&str>,
    body: &str,
    attempt: u32,
) -> Option<Duration> {
    if attempt + 1 >= DISCORD_ATTEMPTS {
        return None;
    }
    match status {
        Some(429) => {
            let seconds = retry_after
                .and_then(|value| value.trim().parse::<f64>().ok())
                .or_else(|| {
                    serde_json::from_str::<serde_json::Value>(body)
                        .ok()?
                        .get("retry_after")?
                        .as_f64()
                })
                .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
                .unwrap_or(1.0);
            Some(Duration::from_secs_f64(seconds).min(MAX_RATE_LIMIT_WAIT))
        }
        None | Some(500..=599) => Some(Duration::from_secs(1 << attempt)),
        Some(_) => None,
    }
}

pub fn meeting_backoff(failures: u32) -> Option<Duration> {
    if failures == 0 || failures >= MEETING_ATTEMPTS {
        return None;
    }
    Some(FIRST_MEETING_RETRY * (1 << (failures - 1)))
}

pub fn turno_delay(attempt: u32) -> Option<Duration> {
    (attempt + 1 < TURNO_ATTEMPTS).then(|| Duration::from_secs(1 << attempt))
}

pub fn is_fatal(status: u16) -> bool {
    status == 401
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limit_waits_what_discord_asks() {
        assert_eq!(
            discord_delay(Some(429), Some("2.5"), "", 0),
            Some(Duration::from_millis(2500))
        );
        assert_eq!(
            discord_delay(Some(429), None, r#"{"retry_after": 0.75}"#, 0),
            Some(Duration::from_millis(750))
        );
        assert_eq!(
            discord_delay(Some(429), None, "no es json", 0),
            Some(Duration::from_secs(1))
        );
        assert_eq!(
            discord_delay(Some(429), Some("3600"), "", 0),
            Some(Duration::from_secs(60))
        );
    }

    #[test]
    fn server_and_network_errors_back_off_and_then_stop() {
        assert_eq!(
            discord_delay(Some(502), None, "", 0),
            Some(Duration::from_secs(1))
        );
        assert_eq!(
            discord_delay(None, None, "", 2),
            Some(Duration::from_secs(4))
        );
        assert_eq!(discord_delay(None, None, "", DISCORD_ATTEMPTS - 1), None);
    }

    #[test]
    fn client_errors_are_not_retried() {
        assert_eq!(discord_delay(Some(400), None, "", 0), None);
        assert_eq!(discord_delay(Some(403), None, "", 0), None);
        assert!(is_fatal(401));
        assert!(!is_fatal(403));
        assert!(!is_fatal(404));
    }

    #[test]
    fn meeting_backoff_doubles_until_it_gives_up() {
        assert_eq!(meeting_backoff(1), Some(Duration::from_secs(30)));
        assert_eq!(meeting_backoff(2), Some(Duration::from_secs(60)));
        assert_eq!(meeting_backoff(4), Some(Duration::from_secs(240)));
        assert_eq!(meeting_backoff(MEETING_ATTEMPTS), None);
        assert_eq!(meeting_backoff(0), None);
    }

    #[test]
    fn turno_retries_double_and_then_stop() {
        assert_eq!(turno_delay(0), Some(Duration::from_secs(1)));
        assert_eq!(turno_delay(1), Some(Duration::from_secs(2)));
        assert_eq!(
            turno_delay(TURNO_ATTEMPTS - 2),
            Some(Duration::from_secs(16))
        );
        assert_eq!(turno_delay(TURNO_ATTEMPTS - 1), None);
    }
}
