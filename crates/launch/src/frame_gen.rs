//! Frame generation: one choice per game between MAKO ([`crate::mako`]) and Lossless Scaling
//! ([`crate::lsfg`]).

use heronite_i18n::tr;
use serde_json::{Map, Value};

use crate::env::Env;
use crate::plan::PlanContext;
use crate::probe::Probe;
use crate::settings::GameSettings;
use crate::{lsfg, mako};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Method {
    #[default]
    Off,
    Mako,
    Lsfg,
}

impl Method {
    /// The method of a game's settings.
    pub fn of(m: &Map<String, Value>) -> Self {
        let on = |key: &str| m.get(key) == Some(&Value::Bool(true));
        Self::pick(on(mako::KEY_ENABLED), on(lsfg::KEY_ENABLED))
    }

    /// [`Method::of`] for settings already read.
    pub fn of_settings(s: &GameSettings) -> Self {
        Self::pick(s.mako.enabled, s.lsfg.enabled)
    }

    fn pick(mako: bool, lsfg: bool) -> Self {
        match (mako, lsfg) {
            (true, _) => Method::Mako,
            (false, true) => Method::Lsfg,
            _ => Method::Off,
        }
    }

    /// The keys and values that choose this method (both switches).
    pub fn select(self) -> [(&'static str, Value); 2] {
        [(mako::KEY_ENABLED, Value::Bool(self == Method::Mako)), (lsfg::KEY_ENABLED, Value::Bool(self == Method::Lsfg))]
    }
}

/// What frame generation adds to a launch besides its variables.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Applied {
    /// `mako-launch`: goes in the wrapper list after the sandbox and before umu (see
    /// [`crate::env::build_wrappers_in`]).
    pub wrapper: Option<String>,
    /// MAKO or Heronite's files next to it are not there yet: the launch puts them in place first
    /// ([`crate::plan::PrepSpec::mako`]).
    pub prepare: bool,
    pub notes: Vec<String>,
}

/// Adds the chosen method to a launch.
pub(crate) fn apply(env: &mut Env, s: &GameSettings, ctx: &PlanContext, probe: &dyn Probe) -> Result<Applied, String> {
    match Method::of_settings(s) {
        Method::Off => Ok(Applied::default()),
        Method::Lsfg => lsfg::apply(env, &s.lsfg, &ctx.global, probe).map(|_| Applied::default()),
        Method::Mako => Ok(apply_mako(env, s, ctx, probe)),
    }
}

fn apply_mako(env: &mut Env, s: &GameSettings, ctx: &PlanContext, probe: &dyn Probe) -> Applied {
    if let Err(why) = ctx.mako_support {
        return Applied {
            notes: vec![tr!("The game starts without MAKO frame generation: {reason}", reason = why.reason())],
            ..Default::default()
        };
    }
    let text = |p: std::path::PathBuf| p.to_string_lossy().into_owned();
    let launcher = text(mako::launcher(&ctx.paths));
    let missing = !probe.exists(&launcher);
    env.extend(mako::env_for(&s.mako, &ctx.paths));
    // The layer finds its frame generation program next to its library: the
    // folder must be at the same path inside umu's container.
    crate::shared_folders::share_with_container(env, &text(mako::dir(&ctx.paths)), probe);
    let mut notes = Vec::new();
    if missing {
        notes.push(tr!("MAKO frame generation is not installed yet; it will be downloaded").to_string());
    }
    let own = [mako::launcher_config(&ctx.paths, s.mako.hdr), mako::live::launcher_in(&mako::dir(&ctx.paths))];
    let prepare = missing || own.into_iter().any(|f| !probe.exists(&text(f)));
    Applied { wrapper: Some(launcher), prepare, notes }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::FakeProbe;
    use heronite_data::DataPaths;
    use serde_json::json;

    fn settings(v: Value) -> GameSettings {
        GameSettings::from_map(v.as_object().unwrap(), "/home/u")
    }

    #[test]
    fn mako_wins_and_lsfg_is_not_asked_for() {
        let mut ctx = PlanContext::load(&DataPaths::at("/d"));
        ctx.mako_support = Ok(());
        let both = settings(json!({"heroniteMako": true, "heroniteLsfg": true, "heroniteMakoHdr": true}));
        let launcher = mako::launcher(&ctx.paths).to_string_lossy().into_owned();
        let conf = mako::launcher_config(&ctx.paths, true).to_string_lossy().into_owned();
        let own = mako::live::launcher_in(&mako::dir(&ctx.paths)).to_string_lossy().into_owned();
        let probe = FakeProbe::new("/home/u").with_path(&launcher).with_path(&conf).with_path(&own);
        let mut env = Env::new();
        let a = apply(&mut env, &both, &ctx, &probe).unwrap();
        assert_eq!(a, Applied { wrapper: Some(launcher.clone()), prepare: false, notes: vec![] });
        assert_eq!(env["MAKO_LAUNCH_CONFIG"], conf);
        assert!(!env.keys().any(|k| k.starts_with("LSFG")));
        assert_eq!(env["PRESSURE_VESSEL_FILESYSTEMS_RW"], mako::dir(&ctx.paths).to_string_lossy());

        let lsfg = settings(json!({"heroniteLsfg": true}));
        assert!(apply(&mut Env::new(), &lsfg, &ctx, &probe).unwrap_err().contains("lsfg-vk"));
        assert_eq!(apply(&mut Env::new(), &settings(json!({})), &ctx, &probe).unwrap(), Applied::default());
    }
}
