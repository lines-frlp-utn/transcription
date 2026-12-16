use crate::transcript::{turns, Line};

const ARGENTINA_OFFSET_SECS: u64 = 3 * 60 * 60;
const DAY_SECS: u64 = 24 * 60 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LocalTime {
    year: u64,
    month: u64,
    day: u64,
    hour: u64,
    minute: u64,
}

impl LocalTime {
    fn from_unix(unix: u64) -> Self {
        let local = unix.saturating_sub(ARGENTINA_OFFSET_SECS);
        let days = local / DAY_SECS + 719_468;
        let era = days / 146_097;
        let day_of_era = days % 146_097;
        let year_of_era =
            (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let shifted_month = (5 * day_of_year + 2) / 153;
        let month = if shifted_month < 10 {
            shifted_month + 3
        } else {
            shifted_month - 9
        };
        Self {
            year: year_of_era + era * 400 + u64::from(month <= 2),
            month,
            day: day_of_year - (153 * shifted_month + 2) / 5 + 1,
            hour: local % DAY_SECS / 3_600,
            minute: local % 3_600 / 60,
        }
    }
}

pub fn file_name(started: u64) -> String {
    let at = LocalTime::from_unix(started);
    format!(
        "minuta-{:04}-{:02}-{:02}-{:02}{:02}.md",
        at.year, at.month, at.day, at.hour, at.minute
    )
}

pub fn render(started: u64, lines: &[Line]) -> String {
    let at = LocalTime::from_unix(started);
    let mut out = format!(
        "# Minuta del {:02}/{:02}/{:04}, {:02}:{:02}\n",
        at.day, at.month, at.year, at.hour, at.minute
    );
    for line in turns(lines) {
        out.push_str(&format!("\n**{}:** {}\n", line.speaker, line.text));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_name_uses_the_argentine_date_and_time() {
        assert_eq!(file_name(1_797_455_492), "minuta-2026-12-16-1811.md");
        assert_eq!(file_name(1_798_768_799), "minuta-2026-12-31-2259.md");
        assert_eq!(file_name(1_798_772_400), "minuta-2027-01-01-0000.md");
        assert_eq!(file_name(1_709_175_600), "minuta-2024-02-29-0000.md");
        assert_eq!(file_name(1_709_262_000), "minuta-2024-03-01-0000.md");
    }

    #[test]
    fn render_orders_turns_under_a_dated_title() {
        let line = |at_ms, speaker: &str, text: &str| Line {
            at_ms,
            speaker: speaker.into(),
            text: text.into(),
        };
        assert_eq!(
            render(
                1_797_455_492,
                &[line(5_000, "Beto", "dale"), line(0, "Ana", "arrancamos")]
            ),
            "# Minuta del 16/12/2026, 18:11\n\n**Ana:** arrancamos\n\n**Beto:** dale\n"
        );
    }
}
