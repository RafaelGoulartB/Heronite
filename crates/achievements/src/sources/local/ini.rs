//! Plain-text achievement saves. CODEX and RUNE use one section per
//! achievement. Some writers put all the flags in `[Achievements]` instead.

use std::borrow::Cow;
use std::collections::HashMap;

use chrono::{DateTime, Utc};

use super::gbe::Earned;

pub(super) fn text(bytes: &[u8]) -> Result<Cow<'_, str>, String> {
    if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe]) {
        let (words, rest) = rest.as_chunks::<2>();
        if !rest.is_empty() {
            return Err("incomplete UTF-16 character".into());
        }
        let units = words.iter().copied().map(u16::from_le_bytes).collect::<Vec<_>>();
        return String::from_utf16(&units).map(Cow::Owned).map_err(|e| e.to_string());
    }
    // Older Windows INIs can have accents in user names, paths or
    // comments. Keep valid UTF-8 intact and accept Windows-1252 as a fallback.
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    Ok(match std::str::from_utf8(bytes) {
        Ok(s) => Cow::Borrowed(s),
        Err(_) => encoding_rs::WINDOWS_1252.decode_without_bom_handling(bytes).0,
    })
}

fn header(line: &str) -> Option<&str> {
    Some(line.trim_start().strip_prefix('[')?.split_once(']')?.0.trim())
}

fn fields(text: &str) -> impl Iterator<Item = (&str, &str, &str)> {
    let mut section = "";
    text.lines().filter_map(move |line| {
        let line = line.trim();
        if line.starts_with([';', '#']) {
            return None;
        }
        if line.starts_with('[') {
            section = header(line).unwrap_or_default();
            return None;
        }
        let (key, value) = line.split_once('=')?;
        let key = key.trim().trim_matches('"');
        let value = value.split([';', '#']).next()?;
        (!key.is_empty()).then_some((section, key, value.trim().trim_matches(['"', '\''])))
    })
}

pub(super) fn app_id(bytes: &[u8]) -> Option<String> {
    let text = text(bytes).ok()?;
    let id = fields(&text).find_map(|(_, key, value)| key.eq_ignore_ascii_case("AppId").then_some(value))?;
    super::locate::app_id(id)
}

fn unlocked(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" => Some(true),
        "0" | "false" | "no" => Some(false),
        _ => None,
    }
}

fn timestamp(value: &str) -> Option<DateTime<Utc>> {
    super::timestamp(value.parse().ok()?)
}

#[derive(Default)]
struct Row {
    earned: Option<bool>,
    at: Option<DateTime<Utc>>,
    current: Option<u32>,
    max: Option<u32>,
}

impl Row {
    fn finish(self) -> Option<Earned> {
        let progress = self.current.zip(self.max).filter(|&(_, max)| max > 0).map(|(n, max)| (n.min(max), max));
        let earned = self.earned.or(progress.map(|_| false))?;
        Some(Earned { earned, at: self.at.filter(|_| earned), progress })
    }
}

pub(super) fn parse_state(bytes: &[u8]) -> Result<HashMap<String, Earned>, String> {
    let text = text(bytes)?;
    let mut rows: HashMap<&str, Row> = HashMap::new();
    for (section, key, value) in fields(&text) {
        if section.is_empty() {
            continue;
        }
        if section.eq_ignore_ascii_case("Achievements") {
            if key.eq_ignore_ascii_case("count") && value.parse::<u32>().is_ok() {
                continue;
            }
            if let Some(flag) = unlocked(value) {
                rows.entry(key).or_default().earned = Some(flag);
            } else {
                return Err("invalid achievement flag".into());
            }
        } else if section.eq_ignore_ascii_case("AchievementsUnlockTimes") {
            rows.entry(key).or_default().at = timestamp(value);
        } else {
            match key.to_ascii_lowercase().as_str() {
                "achieved" | "unlocked" | "earned" => {
                    rows.entry(section).or_default().earned = Some(unlocked(value).ok_or("invalid achievement flag")?);
                }
                "unlocktime" | "earned_time" => rows.entry(section).or_default().at = timestamp(value),
                "curprogress" | "progress" => rows.entry(section).or_default().current = value.parse().ok(),
                "maxprogress" | "max_progress" => rows.entry(section).or_default().max = value.parse().ok(),
                _ => {}
            }
        }
    }
    let state: HashMap<_, _> = rows.into_iter().filter_map(|(id, row)| Some((id.to_owned(), row.finish()?))).collect();
    if state.is_empty()
        && !text.lines().filter_map(header).any(|s| s.eq_ignore_ascii_case("SteamAchievements") || s.eq_ignore_ascii_case("Achievements"))
    {
        return Err("no achievement flags or progress".into());
    }
    Ok(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_sections_without_turning_counters_or_stale_timestamps_into_unlocks() {
        let state = parse_state(
            b"\xef\xbb\xbf; notes\r\n[First]\r\nUnlockTime = 1700000000\r\nACHIEVED = \"1\" ; comment\r\n\
                [Other]\nAchieved=0\nUnlockTime=1700000100\nCurProgress=7\nMaxProgress=10\n\
                [Untimed]\nAchieved = True\nUnlockTime=0\n[UserStats]\nScore=1234",
        )
        .unwrap();
        assert_eq!(state.len(), 3);
        assert_eq!(state["First"].at.unwrap().timestamp(), 1_700_000_000);
        assert_eq!(state["Other"], Earned { earned: false, at: None, progress: Some((7, 10)) });
        assert!(state["Untimed"].earned && state["Untimed"].at.is_none());
        assert!(parse_state(b"[Stats]\ncount=1").is_err());
        assert!(parse_state(b"[Winner]\nAchieved=maybe").is_err());
    }

    #[test]
    fn reads_grouped_flags_and_utf16_saves() {
        let text = "\u{feff}[Achievements]\nA=1\nB=false\n[AchievementsUnlockTimes]\nA=1700000000000";
        let bytes = text.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>();
        let state = parse_state(&bytes).unwrap();
        assert!(state["A"].earned && !state["B"].earned);
        assert_eq!(state["A"].at.unwrap().timestamp(), 1_700_000_000);
        assert!(parse_state(&bytes[..bytes.len() - 1]).is_err());
    }

    #[test]
    fn accepts_windows_1252_and_keeps_punctuation_in_ids() {
        assert_eq!(app_id(b"[Settings]\nUserName=Jos\xe9\nAppId=480 ; note"), Some("480".into()));
        let state = parse_state(b"; Ol\xe1\n[ACH#1] ; note\nAchieved=1\n[Achievements]\nD;2=true # ok\n#Other=1").unwrap();
        assert_eq!(state.len(), 2);
        assert!(state["ACH#1"].earned && state["D;2"].earned);
        assert!(text(b"local_save_path=Jos\xe9").unwrap().ends_with("José"));
    }

    #[test]
    fn accepts_a_new_save_without_flags_only_for_known_sections() {
        assert!(parse_state(b"[SteamAchievements]\nCount=0").unwrap().is_empty());
        assert!(parse_state(b"[Achievements]\n").unwrap().is_empty());
        assert_eq!(parse_state(b"[Achievements]\nCount=2\nA=1\nB=1").unwrap().len(), 2);
        assert!(!parse_state(b"[Achievements]\nCount=1\nA=0").unwrap().contains_key("Count"));
        assert!(parse_state(b"[Achievements]\nA=invalid").is_err());
        assert!(parse_state(b"[Other]\nCount=0").is_err());
    }
}
