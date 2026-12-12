pub const MESSAGE_LIMIT: usize = 2000;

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

pub fn nonce(key: &str, part: usize) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in key.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}-{part}")
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(chunks("  hola  ", MESSAGE_LIMIT), vec!["hola".to_string()]);
        assert!(chunks("   ", MESSAGE_LIMIT).is_empty());
    }

    #[test]
    fn redact_hides_every_copy_of_the_token() {
        assert_eq!(redact("token y token", "token"), "[token] y [token]");
        assert_eq!(redact("hola", ""), "hola");
    }

    #[test]
    fn nonce_is_stable_short_and_distinct_per_part() {
        let first = nonce("reunion-1710000000.json", 0);
        assert_eq!(first, nonce("reunion-1710000000.json", 0));
        assert_ne!(first, nonce("reunion-1710000000.json", 1));
        assert_ne!(first, nonce("reunion-1710000001.json", 0));
        assert!(nonce("x", 999).len() <= 25);
    }
}
