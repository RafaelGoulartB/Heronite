//! Ids, the text an author writes, addresses and digests: checked the same
//! way for every kind of extension.

use sha2::{Digest, Sha256};

/// Whether `id` is lowercase letters and digits in groups joined by single
/// dashes, 2 to 40 characters long. Such an id is also a safe folder name
/// on every system (see [`is_windows_reserved`] for the names it may still
/// not be).
pub fn valid_id(id: &str) -> bool {
    (2..=40).contains(&id.len())
        && id.split('-').all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
}

/// Whether `c` is an invisible formatting character: a soft hyphen, a
/// zero-width space or joiner, a byte order mark, a bidirectional override
/// or isolate (which can make text read as something else), invisible
/// operators and tags... or a line or paragraph separator: text that shows
/// differently from what it is.
pub fn is_format_char(c: char) -> bool {
    matches!(
        c as u32,
        0xad | 0x600..=0x605
            | 0x61c
            | 0x6dd
            | 0x70f
            | 0x890..=0x891
            | 0x8e2
            | 0x180e
            | 0x200b..=0x200f
            | 0x2028..=0x202e
            | 0x2060..=0x2064
            | 0x2066..=0x206f
            | 0xfeff
            | 0xfff9..=0xfffb
            | 0x110bd
            | 0x110cd
            | 0x13430..=0x1343f
            | 0x1bca0..=0x1bca3
            | 0x1d173..=0x1d17a
            | 0xe0001
            | 0xe0020..=0xe007f
    )
}

/// Text of 1..=`max_chars` characters an author wrote for `field`: no
/// control characters (line breaks only when `allow_newlines`, and only
/// `\n`), no invisible formatting characters ([`is_format_char`]). The error
/// names `field`.
pub fn check_text(field: &str, value: &str, max_chars: usize, allow_newlines: bool) -> Result<(), String> {
    if value.is_empty() {
        return Err(format!("{field} is empty"));
    }
    if value.chars().count() > max_chars {
        return Err(format!("{field} is longer than {max_chars} characters"));
    }
    if value.chars().any(|c| c.is_control() && !(allow_newlines && c == '\n')) {
        return Err(format!("{field} has control characters or line breaks"));
    }
    if value.chars().any(is_format_char) {
        return Err(format!("{field} has invisible formatting characters"));
    }
    Ok(())
}

/// `s` (an author's or a script's) on one line of the log: line breaks,
/// other control and format characters written as escapes.
pub fn one_line(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_control() || is_format_char(c) {
            out.extend(c.escape_debug());
        } else {
            out.push(c);
        }
    }
    out
}

/// Whether `url` is an `https` address with a host and no user or password.
pub fn https_url(url: &str) -> bool {
    match url::Url::parse(url) {
        Ok(u) => u.scheme() == "https" && u.host_str().is_some_and(|h| !h.is_empty()) && u.username().is_empty() && u.password().is_none(),
        Err(_) => false,
    }
}

/// Whether `s` is a SHA-256 written as 64 lowercase hex digits.
pub fn is_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The SHA-256 of `bytes`, as lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// The SHA-256 (hex) of a set of files, whatever folder or archive they came
/// in: for each file in name order, its name, a zero byte, its length (8
/// bytes, little endian) and its bytes. The same files give the same digest
/// in any order.
pub fn content_digest(files: &[(String, Vec<u8>)]) -> String {
    let mut sorted: Vec<&(String, Vec<u8>)> = files.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut h = Sha256::new();
    for (name, bytes) in sorted {
        h.update(name.as_bytes());
        h.update([0]);
        h.update((bytes.len() as u64).to_le_bytes());
        h.update(bytes);
    }
    hex(&h.finalize())
}

/// Whether `name` (one part of a path) is a file name Windows cannot hold as
/// given: a device name (`CON`, `PRN`, `AUX`, `NUL`, `COM1`-`COM9`,
/// `LPT1`-`LPT9`, also with an extension such as `nul.txt`, in any case), a
/// name ending in a dot or a space, or one with `< > : " / \ | ? *` or a
/// control character. A package with such a name could not be installed the
/// same way everywhere, so it is refused everywhere.
pub fn is_windows_reserved(name: &str) -> bool {
    if name.is_empty() || name.ends_with(['.', ' ']) {
        return true;
    }
    if name.chars().any(|c| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')) {
        return true;
    }
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ').to_ascii_uppercase();
    match stem.as_str() {
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" => true,
        s => {
            let device = s.strip_prefix("COM").or_else(|| s.strip_prefix("LPT"));
            // COM¹ and friends are devices too.
            device.is_some_and(|n| matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "\u{b9}" | "\u{b2}" | "\u{b3}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_plain_lowercase_words() {
        for good in ["ab", "vndb", "my-theme", "a1-b2-c3", &"x".repeat(40)] {
            assert!(valid_id(good), "{good}");
        }
        for bad in ["", "a", "Ab", "a_b", "-ab", "ab-", "a--b", "a b", "a.b", "../ab", "ab/c", "é-a", &"x".repeat(41)] {
            assert!(!valid_id(bad), "{bad}");
        }
    }

    #[test]
    fn author_text_is_plain_and_visible() {
        assert!(check_text("name", "Nord", 40, false).is_ok());
        assert_eq!(check_text("name", "", 40, false), Err("name is empty".into()));
        assert_eq!(check_text("name", &"x".repeat(41), 40, false), Err("name is longer than 40 characters".into()));
        assert!(check_text("name", &"é".repeat(40), 40, false).is_ok(), "characters, not bytes");
        assert!(check_text("name", "a\nb", 40, false).unwrap_err().contains("line breaks"));
        assert!(check_text("description", "a\nb", 40, true).is_ok());
        assert!(check_text("description", "a\r\nb", 40, true).is_err(), "only \\n");
        assert!(check_text("name", "a\u{7}b", 40, false).is_err());
        for invisible in ['\u{202e}', '\u{2066}', '\u{200b}', '\u{200d}', '\u{feff}', '\u{ad}', '\u{2028}', '\u{e0041}'] {
            let text = format!("safe{invisible}txt");
            assert!(check_text("name", &text, 40, true).unwrap_err().contains("invisible"), "{:x}", invisible as u32);
        }
    }

    #[test]
    fn one_line_escapes_what_hides() {
        assert_eq!(one_line("a\nb\t\u{202e}c"), "a\\nb\\t\\u{202e}c");
        assert_eq!(one_line("plain é"), "plain é");
    }

    #[test]
    fn https_addresses_only() {
        assert!(https_url("https://github.com/me/theme/releases/download/v1/theme-1.0.0.zip"));
        assert!(!https_url("http://example.org/a.zip"));
        assert!(!https_url("https://user@example.org/a.zip"));
        assert!(!https_url("https://u:p@example.org/a.zip"));
        assert!(!https_url("file:///etc/passwd"));
        assert!(!https_url("example.org/a.zip"));
        assert!(!https_url(""));
    }

    #[test]
    fn digests() {
        assert_eq!(sha256_hex(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert!(is_sha256(&sha256_hex(b"x")));
        assert!(!is_sha256(&sha256_hex(b"x").to_ascii_uppercase()));
        assert!(!is_sha256(&sha256_hex(b"x")[1..]));
        assert!(!is_sha256(&"g".repeat(64)));
        let a = vec![("b.txt".to_owned(), b"2".to_vec()), ("a.txt".to_owned(), b"1".to_vec())];
        let b = vec![("a.txt".to_owned(), b"1".to_vec()), ("b.txt".to_owned(), b"2".to_vec())];
        assert_eq!(content_digest(&a), content_digest(&b), "in any order");
        // The length is part of it: moving a byte between name and content changes it.
        let c = vec![("a.tx".to_owned(), b"t1".to_vec()), ("b.txt".to_owned(), b"2".to_vec())];
        assert_ne!(content_digest(&a), content_digest(&c));
        assert!(is_sha256(&content_digest(&[])));
    }

    #[test]
    fn names_windows_cannot_hold() {
        for bad in [
            "CON",
            "con",
            "nul.txt",
            "Aux.tar.gz",
            "COM1",
            "lpt9.ttf",
            "com\u{b9}",
            "prn ",
            "a.",
            "a ",
            "a:b",
            "a*b",
            "a?b",
            "a|b",
            "a<b",
            "a\"b",
            "a\\b",
            "a\u{1}b",
            "",
            "CONIN$",
        ] {
            assert!(is_windows_reserved(bad), "{bad:?}");
        }
        for good in ["console.xml", "nul-theme", "com10", "lpt", "COM0", "auxiliary.png", "theme.toml", ".hidden", "fonts"] {
            assert!(!is_windows_reserved(good), "{good:?}");
        }
    }
}
