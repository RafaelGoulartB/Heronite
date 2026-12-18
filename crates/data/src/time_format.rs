use anyhow::Result;
use heronite_i18n::TimeFormat;
use serde_json::Value;

use crate::json_store;
use crate::paths::AppPaths;

const KEY: &str = "timeFormat";

/// The choice in `appearance.json`.
pub fn load(paths: &AppPaths) -> TimeFormat {
    saved(paths).unwrap_or_default()
}

fn saved(paths: &AppPaths) -> Option<TimeFormat> {
    json_store::read_value(&paths.appearance()).ok().and_then(|v| v.get(KEY).and_then(Value::as_str).map(TimeFormat::parse))
}

/// Before there was a choice, the console theme held the clock's format: a
/// 12-hour clock picked there becomes the choice, saved before the console
/// theme is saved again (which writes its clock as only shown or hidden).
pub fn carry_over_console_clock(paths: &AppPaths) -> Result<()> {
    if saved(paths).is_some() {
        return Ok(());
    }
    let console = json_store::read_value(&paths.console_prefs()).unwrap_or(Value::Null);
    if console.pointer("/theme/interface/clock").and_then(Value::as_str) == Some("12h") {
        save(paths, TimeFormat::H12)?;
    }
    Ok(())
}

/// Writes the choice, keeping the other keys of the file.
pub fn save(paths: &AppPaths, format: TimeFormat) -> Result<()> {
    json_store::update_value(&paths.appearance(), |doc| {
        if !doc.is_object() {
            *doc = Value::Object(Default::default());
        }
        doc.as_object_mut().expect("object").insert(KEY.into(), Value::from(format.as_str()));
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_the_console_clock_carries_over() {
        let dir = tempfile::tempdir().unwrap();
        let p = AppPaths { config: dir.path().join("cfg"), cache: dir.path().join("cache") };
        assert_eq!(load(&p), TimeFormat::Auto);
        std::fs::create_dir_all(&p.config).unwrap();
        std::fs::write(p.console_prefs(), r#"{"theme": {"interface": {"clock": "24h"}}}"#).unwrap();
        carry_over_console_clock(&p).unwrap();
        assert_eq!(load(&p), TimeFormat::Auto, "24 h was the default: it says nothing");
        assert!(!p.appearance().exists());
        std::fs::write(p.console_prefs(), r#"{"theme": {"interface": {"clock": "12h"}}}"#).unwrap();
        carry_over_console_clock(&p).unwrap();
        std::fs::write(p.console_prefs(), r#"{"theme": {"interface": {"clock": "on"}}}"#).unwrap();
        assert_eq!(load(&p), TimeFormat::H12, "saved, so the console theme's next save keeps it");
        save(&p, TimeFormat::H24).unwrap();
        std::fs::write(p.console_prefs(), r#"{"theme": {"interface": {"clock": "12h"}}}"#).unwrap();
        carry_over_console_clock(&p).unwrap();
        assert_eq!(load(&p), TimeFormat::H24, "a choice wins");
        let mut doc = json_store::read_value(&p.appearance()).unwrap();
        doc["language"] = "fr".into();
        std::fs::write(p.appearance(), doc.to_string()).unwrap();
        save(&p, TimeFormat::Auto).unwrap();
        assert_eq!(load(&p), TimeFormat::Auto);
        assert_eq!(json_store::read_value(&p.appearance()).unwrap()["language"], "fr");
    }
}
