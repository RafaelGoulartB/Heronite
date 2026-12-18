use heronite_data::DataPaths;

/// Registers `heronite://` for this executable (Windows; nothing elsewhere, nor for a copy of the data folder).
pub fn sync(data_paths: &DataPaths) {
    #[cfg(windows)]
    if data_paths.is_default() && heronite_platform::dirs::portable_root().is_none() {
        let exe = super::shortcuts::own_exe();
        if let Err(e) = windows::register(windows::CLASSES_KEY, &exe) {
            log::warn!("registering heronite:// links: {e}");
        }
    }
    #[cfg(not(windows))]
    let _ = data_paths;
}

#[cfg(windows)]
mod windows {
    use std::path::Path;

    use heronite_platform::registry::{set_string, string, Hive};

    /// The scheme's key under `HKEY_CURRENT_USER`.
    pub(super) const CLASSES_KEY: &str = r"Software\Classes\heronite";

    /// Writes the scheme under `key` (`HKEY_CURRENT_USER`), only what differs.
    pub(super) fn register(key: &str, exe: &Path) -> std::io::Result<()> {
        let exe = exe.display();
        let open = format!(r"{key}\shell\open\command");
        let values = [
            (key.to_string(), "", "URL:Heronite".to_string()),
            (key.to_string(), "URL Protocol", String::new()),
            (format!(r"{key}\DefaultIcon"), "", format!("\"{exe}\",0")),
            (open, "", format!("\"{exe}\" \"%1\"")),
        ];
        for (key, name, value) in values {
            if string(Hive::CurrentUser, &key, name).as_deref() != Some(value.as_str()) {
                set_string(Hive::CurrentUser, &key, name, &value)?;
            }
        }
        Ok(())
    }
}
