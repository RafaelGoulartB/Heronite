use std::str::FromStr;

/// The value of `name` when it is set and not empty.
pub fn value(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// `name` is set to anything but `""` or `"0"`.
pub fn flag(name: &str) -> bool {
    value(name).is_some_and(|v| v != "0")
}

/// `name` parsed as `T` (unset, empty or unparsable: `None`).
pub fn parse<T: FromStr>(name: &str) -> Option<T> {
    value(name)?.parse().ok()
}

/// The user's folder, for `~` and the folders made from it: `HOME` on Linux; on Windows, which sets no `HOME` of its own, the profile folder (`C:\Users\<name>`).
pub fn home() -> Option<String> {
    if cfg!(windows) {
        heronite_platform::dirs::home().map(|h| h.to_string_lossy().into_owned()).filter(|h| !h.is_empty())
    } else {
        std::env::var("HOME").ok()
    }
}
