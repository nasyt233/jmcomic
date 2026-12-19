//! Parsing of JMComic ids from numbers, `JM123` / `123jm` strings and URLs.

use crate::error::{Error, Result};

fn digits_at(text: &str) -> Option<String> {
    let digits: String = text.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        None
    } else {
        Some(digits)
    }
}

fn digits_after_marker(text: &str, marker: &str) -> Option<(usize, String)> {
    let lower = text.to_ascii_lowercase();
    let pos = lower.find(marker)?;
    digits_at(&text[pos + marker.len()..]).map(|id| (pos, id))
}

fn is_separator(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '-' | '_' | '#' | ':' | '：')
}

fn jm_prefix_id(text: &str) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    for i in 0..chars.len().saturating_sub(1) {
        if chars[i].eq_ignore_ascii_case(&'j') && chars[i + 1].eq_ignore_ascii_case(&'m') {
            let mut k = i + 2;
            while k < chars.len() && is_separator(chars[k]) {
                k += 1;
            }
            let start = k;
            while k < chars.len() && chars[k].is_ascii_digit() {
                k += 1;
            }
            if k > start {
                return Some(chars[start..k].iter().collect());
            }
        }
    }
    None
}

fn jm_suffix_id(text: &str) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    for i in 0..chars.len().saturating_sub(1) {
        if chars[i].eq_ignore_ascii_case(&'j') && chars[i + 1].eq_ignore_ascii_case(&'m') {
            // `123jmp` is not an id, but `123jm下载` is.
            if chars
                .get(i + 2)
                .is_some_and(|ch| ch.is_ascii_alphanumeric())
            {
                continue;
            }
            let mut k = i;
            while k > 0 && is_separator(chars[k - 1]) {
                k -= 1;
            }
            let end = k;
            while k > 0 && chars[k - 1].is_ascii_digit() {
                k -= 1;
            }
            if k < end {
                return Some(chars[k..end].iter().collect());
            }
        }
    }
    None
}

/// Normalize any supported JM id form into a plain decimal string.
///
/// Accepted inputs include plain digits, `JM123`, `JM-123`, `123jm`,
/// `#123`, album/photo URLs, `?id=123`, and text containing `JM123` / `123jm`.
pub fn parse_id(input: impl ToString) -> Result<String> {
    let raw = input.to_string();
    let text = raw.trim();

    if text.is_empty() {
        return Err(Error::InvalidInput("empty JM id".into()));
    }
    if text.chars().all(|c| c.is_ascii_digit()) {
        return Ok(text.to_string());
    }
    if let Some(rest) = text.strip_prefix('#') {
        let rest = rest.trim();
        if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
            return Ok(rest.to_string());
        }
    }

    // URLs and page paths are checked before the generic JM patterns so that
    // `/album/123?name=jm456` resolves to 123, not 456.
    let mut url_matches: Vec<(usize, String)> = Vec::new();
    for marker in ["photos/", "photo/", "albums/", "album/", "?id=", "&id="] {
        if let Some(found) = digits_after_marker(text, marker) {
            url_matches.push(found);
        }
    }
    if let Some((_, id)) = url_matches.into_iter().min_by_key(|(pos, _)| *pos) {
        return Ok(id);
    }
    if let Some(id) = jm_prefix_id(text) {
        return Ok(id);
    }
    if let Some(id) = jm_suffix_id(text) {
        return Ok(id);
    }

    Err(Error::InvalidInput(format!("not a JM id: {raw}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_common_forms() {
        assert_eq!(parse_id("500000").unwrap(), "500000");
        assert_eq!(parse_id("JM500000").unwrap(), "500000");
        assert_eq!(parse_id("jm500000").unwrap(), "500000");
        assert_eq!(parse_id("JM-500000").unwrap(), "500000");
        assert_eq!(parse_id("JM 500000").unwrap(), "500000");
        assert_eq!(parse_id("500000jm").unwrap(), "500000");
        assert_eq!(parse_id("500000JM").unwrap(), "500000");
        assert_eq!(parse_id("500000 jm").unwrap(), "500000");
        assert_eq!(parse_id("#500000").unwrap(), "500000");
        assert_eq!(parse_id("车牌 JM500000 下载").unwrap(), "500000");
        assert_eq!(parse_id("车牌 500000jm 下载").unwrap(), "500000");
        assert_eq!(
            parse_id("https://18comic.vip/album/500000/").unwrap(),
            "500000"
        );
        assert_eq!(parse_id("https://x.test/photo/123?x=1").unwrap(), "123");
        assert_eq!(parse_id("https://x.test/album/?id=777").unwrap(), "777");
        assert_eq!(
            parse_id("https://x.test/album/123?name=jm456").unwrap(),
            "123"
        );
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_id("").is_err());
        assert!(parse_id("abc").is_err());
        assert!(parse_id("JMabc").is_err());
        assert!(parse_id("123jmp").is_err());
    }
}
