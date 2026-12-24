//! The system's regional settings.

/// Short date in the user's regional settings (strftime or Windows syntax).
pub fn date_pattern() -> Option<String> {
    imp::date_pattern()
}

/// Whether the system writes times of day with a 24-hour clock; `None` when
/// it does not say (a `C` locale, a locale that is not installed).
pub fn clock_24h() -> Option<bool> {
    imp::time_pattern().and_then(|p| pattern_is_24h(&p))
}

/// A system time pattern: glibc's `strftime` (`%r`, `%I:%M:%S %p`, `%T`,
/// `%H:%M`) or Windows' (`h:mm tt`, `HH:mm`).
fn pattern_is_24h(pattern: &str) -> Option<bool> {
    if ["%r", "%I", "%l"].iter().any(|t| pattern.contains(t)) {
        return Some(false);
    }
    if ["%T", "%H", "%k", "%R"].iter().any(|t| pattern.contains(t)) {
        return Some(true);
    }
    if pattern.contains('%') {
        return None;
    }
    if pattern.contains('H') {
        Some(true)
    } else if pattern.contains('h') {
        Some(false)
    } else {
        None
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::ffi::CStr;

    pub(super) fn time_pattern() -> Option<String> {
        pattern(libc::T_FMT)
    }

    pub(super) fn date_pattern() -> Option<String> {
        pattern(libc::D_FMT)
    }

    /// Read LC_TIME without changing the process's own locale.
    fn pattern(item: libc::nl_item) -> Option<String> {
        let name = ["LC_ALL", "LC_TIME", "LANG"].into_iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.trim().is_empty()))?;
        if matches!(name.split('.').next(), Some("C" | "POSIX")) {
            return None;
        }
        // SAFETY: an empty name reads the locale from the environment; a null
        // result is a failure, and every locale made here is freed below.
        let loc = unsafe { libc::newlocale(libc::LC_TIME_MASK, c"".as_ptr(), std::ptr::null_mut()) };
        if loc.is_null() {
            return None;
        }
        // SAFETY: `loc` is valid until freed; the returned text belongs to it
        // and is copied before it is freed.
        let pattern = unsafe {
            let p = libc::nl_langinfo_l(item, loc);
            let text = (!p.is_null()).then(|| CStr::from_ptr(p).to_string_lossy().into_owned());
            libc::freelocale(loc);
            text
        };
        pattern.filter(|p| !p.is_empty())
    }
}

#[cfg(windows)]
mod imp {
    use crate::registry::{self, Hive};

    pub(super) fn date_pattern() -> Option<String> {
        registry::string(Hive::CurrentUser, r"Control Panel\International", "sShortDate")
    }

    /// The short time of Region settings (what the taskbar clock shows),
    /// with the user's own changes to it.
    pub(super) fn time_pattern() -> Option<String> {
        registry::string(Hive::CurrentUser, r"Control Panel\International", "sShortTime").filter(|p| !p.is_empty())
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod imp {
    pub(super) fn date_pattern() -> Option<String> {
        None
    }

    pub(super) fn time_pattern() -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::pattern_is_24h;

    #[test]
    fn reads_glibc_and_windows_patterns() {
        assert_eq!(pattern_is_24h("%r"), Some(false));
        assert_eq!(pattern_is_24h("%I:%M:%S %p %Z"), Some(false));
        assert_eq!(pattern_is_24h("%T"), Some(true));
        assert_eq!(pattern_is_24h("%H:%M:%S"), Some(true));
        assert_eq!(pattern_is_24h("%Hh%M"), Some(true));
        assert_eq!(pattern_is_24h("h:mm tt"), Some(false));
        assert_eq!(pattern_is_24h("HH:mm"), Some(true));
        assert_eq!(pattern_is_24h("tt hh:mm"), Some(false));
        assert_eq!(pattern_is_24h("%X"), None);
        assert_eq!(pattern_is_24h(""), None);
    }
}
