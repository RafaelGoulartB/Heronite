//! User-configured filesystem access, independent of how resource paths are resolved.

use std::collections::BTreeMap;

use heronite_i18n::tr;
use serde_json::{json, Map, Value};

pub use heronite_data::game_config::SANDBOX_FILESYSTEM_KEY as KEY;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Denied,
    ReadOnly,
    ReadWrite,
}

impl Access {
    fn parse(value: &Value) -> Option<Self> {
        match value.as_str()? {
            "denied" => Some(Self::Denied),
            "readOnly" => Some(Self::ReadOnly),
            "readWrite" => Some(Self::ReadWrite),
            _ => None,
        }
    }

    fn value(self) -> Value {
        Value::String(
            match self {
                Self::Denied => "denied",
                Self::ReadOnly => "readOnly",
                Self::ReadWrite => "readWrite",
            }
            .into(),
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Resource {
    GameInstallation,
    GameHome,
    GameSaves,
    WinePrefix,
    Runtime,
    SystemLibraries,
    GameConfig,
    GameData,
    GameCache,
    Temporary,
    HostHome,
}

impl Resource {
    pub const ALL: [Self; 11] = [
        Self::GameInstallation,
        Self::GameHome,
        Self::GameSaves,
        Self::WinePrefix,
        Self::Runtime,
        Self::SystemLibraries,
        Self::GameConfig,
        Self::GameData,
        Self::GameCache,
        Self::Temporary,
        Self::HostHome,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::GameInstallation => "gameInstallation",
            Self::GameHome => "gameHome",
            Self::GameSaves => "gameSaves",
            Self::WinePrefix => "winePrefix",
            Self::Runtime => "runtime",
            Self::SystemLibraries => "systemLibraries",
            Self::GameConfig => "gameConfig",
            Self::GameData => "gameData",
            Self::GameCache => "gameCache",
            Self::Temporary => "temporary",
            Self::HostHome => "hostHome",
        }
    }

    pub fn default_access(self) -> Access {
        match self {
            Self::GameInstallation | Self::Runtime | Self::SystemLibraries => Access::ReadOnly,
            Self::HostHome => Access::Denied,
            Self::GameHome | Self::GameSaves | Self::WinePrefix | Self::GameConfig | Self::GameData | Self::GameCache | Self::Temporary => {
                Access::ReadWrite
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdditionalPath {
    pub path: String,
    pub access: Access,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilesystemPolicy {
    defaults: BTreeMap<Resource, Access>,
    pub additional_paths: Vec<AdditionalPath>,
    extra: Map<String, Value>,
    malformed: Option<Value>,
}

impl Default for FilesystemPolicy {
    fn default() -> Self {
        Self {
            defaults: Resource::ALL.into_iter().map(|r| (r, r.default_access())).collect(),
            additional_paths: Vec::new(),
            extra: Map::new(),
            malformed: None,
        }
    }
}

impl FilesystemPolicy {
    pub fn from_value(value: Option<&Value>) -> Self {
        let Some(value) = value.filter(|value| !value.is_null()) else { return Self::default() };
        Self::parse(value).unwrap_or_else(|| Self { malformed: Some(value.clone()), ..Self::default() })
    }

    fn parse(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        let mut policy = Self::default();
        if let Some(defaults) = object.get("defaults") {
            let defaults = defaults.as_object()?;
            for resource in Resource::ALL {
                if let Some(value) = defaults.get(resource.key()) {
                    policy.defaults.insert(resource, Access::parse(value)?);
                }
            }
        }
        if let Some(paths) = object.get("additionalPaths") {
            for entry in paths.as_array()? {
                let path = entry.get("path")?.as_str()?;
                if path.is_empty() || path.contains('\0') || !std::path::Path::new(path).is_absolute() {
                    return None;
                }
                policy.additional_paths.push(AdditionalPath { path: path.to_owned(), access: Access::parse(entry.get("access")?)? });
            }
        }
        policy.extra = object
            .iter()
            .filter(|(k, _)| !matches!(k.as_str(), "defaults" | "additionalPaths"))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        Some(policy)
    }

    pub fn error(&self) -> Option<&'static str> {
        self.malformed.as_ref().map(|_| tr!("Sandbox filesystem permissions are invalid. Correct or reset them before launching."))
    }

    pub fn access(&self, resource: Resource) -> Access {
        self.defaults.get(&resource).copied().unwrap_or_else(|| resource.default_access())
    }

    pub fn installation_access(&self, writable: bool) -> Access {
        if writable {
            Access::ReadWrite
        } else {
            self.access(Resource::GameInstallation)
        }
    }

    pub fn set_access(&mut self, resource: Resource, access: Access) {
        self.defaults.insert(resource, access);
    }

    pub fn to_value(&self) -> Value {
        if let Some(value) = &self.malformed {
            return value.clone();
        }
        let mut object = self.extra.clone();
        let defaults: Map<String, Value> = Resource::ALL.into_iter().map(|r| (r.key().into(), self.access(r).value())).collect();
        object.insert("defaults".into(), Value::Object(defaults));
        object.insert(
            "additionalPaths".into(),
            Value::Array(self.additional_paths.iter().map(|entry| json!({ "path": entry.path, "access": entry.access.value() })).collect()),
        );
        Value::Object(object)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_additional_paths_round_trip_without_losing_unknown_fields() {
        let dir = tempfile::tempdir().unwrap();
        let mods = dir.path().join("mods");
        let path = mods.to_str().unwrap();
        let value = json!({
            "defaults": { "gameInstallation": "readWrite", "unknownResource": "readWrite" },
            "additionalPaths": [{ "path": path, "access": "readOnly" }],
            "futureOption": { "kept": true }
        });
        let mut policy = FilesystemPolicy::from_value(Some(&value));
        assert_eq!(policy.access(Resource::GameInstallation), Access::ReadWrite);
        assert_eq!(policy.access(Resource::GameHome), Access::ReadWrite);
        assert_eq!(policy.access(Resource::HostHome), Access::Denied);
        assert_eq!(policy.additional_paths, [AdditionalPath { path: path.into(), access: Access::ReadOnly }]);
        assert_eq!(policy.to_value()["futureOption"], json!({ "kept": true }));

        policy.set_access(Resource::GameInstallation, Access::ReadOnly);
        assert_eq!(FilesystemPolicy::from_value(Some(&policy.to_value())), policy);
    }
}
