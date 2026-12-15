//! Splitting the arguments a user types for a game or a wrapper.

/// Splits `text` like a POSIX shell, and never gives up: a line the shell would refuse (a quote
/// that is never closed) still splits, with that quote kept as a character, so `-name Rafa's -x "a
/// b"` gives `-name`, `Rafa's`, `-x`, `a b`.
pub fn split_args(text: &str) -> Vec<String> {
    shlex::split(text).unwrap_or_else(|| split_leniently(text))
}

/// [`split_args`] for a Linux program, [`split_windows_args`] for a Windows one.
pub fn split_args_for(windows: bool, text: &str) -> Vec<String> {
    if windows {
        split_windows_args(text)
    } else {
        split_args(text)
    }
}

fn closing_quote(chars: &[char], from: usize, quote: char) -> Option<usize> {
    let mut i = from;
    while i < chars.len() {
        match chars[i] {
            '\\' if quote == '"' => i += 1,
            c if c == quote => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

fn split_leniently(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let (mut out, mut word, mut in_word) = (Vec::new(), String::new(), false);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let inside_word = in_word && chars.get(i + 1).is_some_and(|n| n.is_alphanumeric()) && chars[i - 1].is_alphanumeric();
        match c {
            '\\' if i + 1 < chars.len() => {
                word.push(chars[i + 1]);
                i += 1;
            }
            '\'' | '"' if !(c == '\'' && inside_word) => match closing_quote(&chars, i + 1, c) {
                Some(end) => {
                    let body = &chars[i + 1..end];
                    if c == '"' {
                        unescape_double(body, &mut word);
                    } else {
                        word.extend(body);
                    }
                    i = end;
                }
                None => word.push(c),
            },
            c if c.is_whitespace() => {
                if in_word {
                    out.push(std::mem::take(&mut word));
                    in_word = false;
                }
                i += 1;
                continue;
            }
            c => word.push(c),
        }
        in_word = true;
        i += 1;
    }
    if in_word {
        out.push(word);
    }
    out
}

fn unescape_double(body: &[char], word: &mut String) {
    let mut chars = body.iter().copied().peekable();
    while let Some(c) = chars.next() {
        match (c, chars.peek()) {
            ('\\', Some(&n)) if matches!(n, '"' | '\\' | '$' | '`') => {
                word.push(n);
                chars.next();
            }
            _ => word.push(c),
        }
    }
}

/// Splits the arguments of a Windows program the way its command line is read
/// (`CommandLineToArgvW`): spaces separate arguments, double quotes group them, `\"` is a quote and
/// other backslashes stay as they are (paths keep their separators, and `\ ` does not escape the
/// space).
pub fn split_windows_args(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut word = String::new();
    let (mut in_word, mut quoted, mut single, mut backslashes) = (false, false, false, 0usize);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        if single {
            single = c != '\'';
            if single {
                word.push(c);
            }
            continue;
        }
        match c {
            '\\' => {
                backslashes += 1;
                in_word = true;
                continue;
            }
            '"' => {
                word.extend(std::iter::repeat_n('\\', backslashes / 2));
                if backslashes % 2 == 1 {
                    word.push('"');
                } else if quoted && chars.get(i) == Some(&'"') {
                    // `""` inside quotes is a quote.
                    i += 1;
                    word.push('"');
                } else {
                    quoted = !quoted;
                }
                in_word = true;
            }
            '\'' if !quoted && opens_single_quote(&chars, i - 1, in_word) => {
                word.extend(std::iter::repeat_n('\\', backslashes));
                single = true;
                in_word = true;
            }
            c if c.is_whitespace() && !quoted => {
                word.extend(std::iter::repeat_n('\\', backslashes));
                if in_word {
                    out.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            c => {
                word.extend(std::iter::repeat_n('\\', backslashes));
                word.push(c);
                in_word = true;
            }
        }
        backslashes = 0;
    }
    word.extend(std::iter::repeat_n('\\', backslashes));
    if in_word {
        out.push(word);
    }
    out
}

fn opens_single_quote(chars: &[char], at: usize, in_word: bool) -> bool {
    let inside_word = in_word && at > 0 && chars[at - 1].is_alphanumeric() && chars.get(at + 1).is_some_and(|c| c.is_alphanumeric());
    !inside_word && chars[at + 1..].contains(&'\'')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_command_lines_split_like_windows_programs_do() {
        assert_eq!(split_windows_args(r#"-a "C:\Program Files\G" b"#), ["-a", r"C:\Program Files\G", "b"]);
        assert_eq!(split_windows_args(r#"/path=C:\x\ "q\"uote" "" end\"#), [r"/path=C:\x\", r#"q"uote"#, "", r"end\"]);
        assert_eq!(split_windows_args(r#""a\\" "x""y""#), [r"a\", r#"x"y"#]);
        assert!(split_windows_args("   ").is_empty());
    }

    #[test]
    fn single_quotes_still_group_in_a_windows_line() {
        assert_eq!(split_windows_args("-x 'a b' -y"), ["-x", "a b", "-y"]);
        assert_eq!(split_windows_args(r#"-p 'C:\My Games\g' "d e""#), ["-p", r"C:\My Games\g", "d e"]);
        assert_eq!(split_windows_args(r#"'a "b" c' "it's""#), [r#"a "b" c"#, "it's"]);
        assert_eq!(split_windows_args("-name Rafa's -x 'a b'"), ["-name", "Rafa's", "-x", "a b"]);
        assert_eq!(split_windows_args("-name Rafa's -x \"a b\""), ["-name", "Rafa's", "-x", "a b"]);
        assert_eq!(split_windows_args("it's"), ["it's"]);
        assert_eq!(split_windows_args("-a 'b c"), ["-a", "'b", "c"]);
        assert_eq!(split_windows_args(r"--path /home/u/My\ Games"), ["--path", r"/home/u/My\", "Games"]);
    }

    #[test]
    fn an_unclosed_quote_is_a_character_not_the_end_of_the_splitting() {
        assert_eq!(split_args(r#"-name Rafa's -x "a b""#), ["-name", "Rafa's", "-x", "a b"]);
        assert_eq!(split_args(r#"-name Rafa's -title 'My Game'"#), ["-name", "Rafa's", "-title", "My Game"]);
        assert_eq!(split_args(r#"--say "it's" he"llo"#), ["--say", "it's", "he\"llo"]);
        assert_eq!(split_args("-a 'b c"), ["-a", "'b", "c"]);
        assert_eq!(split_args(r#"-a "b \"c\" d" it's"#), ["-a", r#"b "c" d"#, "it's"]);
    }
}
