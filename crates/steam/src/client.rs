//! The same settings through the running client (`SteamClient.Apps`), which applies them at once and saves them itself.

use anyhow::{anyhow, Result};
use heronite_shortcuts::steam_client::SteamClient;
use serde_json::{json, Value};

use crate::CompatTool;

/// What the client has for one game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientApp {
    pub launch_options: String,
    /// `""`: Steam's default.
    pub compat_tool: String,
    /// What Steam's default is for this game (display name), when the user has not picked a tool: the client reports its own pick then.
    pub automatic: Option<String>,
    /// Every tool the client offers for the game.
    pub tools: Option<Vec<CompatTool>>,
}

fn app_id_number(app_id: &str) -> Result<u32> {
    app_id.parse().map_err(|_| anyhow!("invalid Steam app id {app_id:?}"))
}

pub fn read(client: &SteamClient, app_id: &str) -> Result<ClientApp> {
    let id = app_id_number(app_id)?;
    // The details come through a callback; give up after a few seconds
    // (a game the account does not own never answers).
    let value = client.eval(&format!(
        r#"(async () => {{
      const details = await new Promise((resolve) => {{
        let done = false
        let reg = null
        const finish = (d) => {{ if (!done) {{ done = true; reg?.unregister(); resolve(d) }} }}
        reg = SteamClient.Apps.RegisterForAppDetails({id}, finish)
        if (done) reg.unregister()
        setTimeout(() => finish(null), 5000)
      }})
      if (!details) throw new Error('Steam has no details for app {id}')
      // The tools are extra (Proton, on Linux): a client without them
      // (Windows) or failing to list them still gives the launch options.
      const list = SteamClient.Apps.GetAvailableCompatTools
      let tools = null
      try {{ tools = typeof list === 'function' ? await list({id}) : null }} catch (e) {{ tools = null }}
      return {{
        launchOptions: details.strLaunchOptions ?? '',
        compatTool: details.strCompatToolName ?? '',
        compatDisplay: details.strCompatToolDisplayName ?? '',
        priority: details.nCompatToolPriority ?? 0,
        tools: Array.isArray(tools) ? tools.map((t) => ({{ name: t.strToolName, display: t.strDisplayName }})) : null,
      }}
    }})()"#
    ))?;
    let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    let tools = value.get("tools").and_then(Value::as_array).map(|list| {
        list.iter()
            .map(|t| CompatTool { name: text(t, "name"), display: text(t, "display"), path: None })
            .filter(|t| !t.name.is_empty())
            .collect()
    });
    // Below the user's priority (250) the tool is Steam's own pick.
    let automatic = value.get("priority").and_then(Value::as_i64).is_some_and(|p| p < 250);
    let (compat_tool, display) = (text(&value, "compatTool"), text(&value, "compatDisplay"));
    let (compat_tool, automatic) = match automatic {
        true if !compat_tool.is_empty() => (String::new(), Some(if display.is_empty() { compat_tool } else { display })),
        _ => (compat_tool, None),
    };
    Ok(ClientApp { launch_options: text(&value, "launchOptions"), compat_tool, automatic, tools })
}

pub fn set_launch_options(client: &SteamClient, app_id: &str, line: &str) -> Result<()> {
    let id = app_id_number(app_id)?;
    let line = Value::String(line.to_string());
    client.eval(&format!("(async () => {{ SteamClient.Apps.SetAppLaunchOptions({id}, {line}); return true }})()"))?;
    Ok(())
}

/// How many games one request to the client reads: each may take up to 5 s to answer, and the
/// client is given 10 s.
const READ_CHUNK: usize = 25;

/// The launch options of each of `app_ids` the client knows (a game it does not answer for is
/// left out), read many at a time.
pub fn launch_options_of(client: &SteamClient, app_ids: &[&str]) -> Result<std::collections::HashMap<String, String>> {
    let mut out = std::collections::HashMap::new();
    for chunk in app_ids.chunks(READ_CHUNK) {
        let ids = chunk.iter().map(|id| app_id_number(id)).collect::<Result<Vec<u32>>>()?;
        let ids = Value::from(ids);
        let value = client.eval(&format!(
            r#"(async () => {{
      const one = (id) => new Promise((resolve) => {{
        let done = false
        let reg = null
        const finish = (d) => {{ if (!done) {{ done = true; reg?.unregister(); resolve(d ? (d.strLaunchOptions ?? '') : null) }} }}
        reg = SteamClient.Apps.RegisterForAppDetails(id, finish)
        if (done) reg.unregister()
        setTimeout(() => finish(null), 5000)
      }})
      const ids = {ids}
      const got = await Promise.all(ids.map(one))
      const out = {{}}
      ids.forEach((id, i) => {{ if (got[i] !== null) out[id] = got[i] }})
      return out
    }})()"#
        ))?;
        if let Some(map) = value.as_object() {
            out.extend(map.iter().filter_map(|(id, line)| Some((id.clone(), line.as_str()?.to_string()))));
        }
    }
    Ok(out)
}

/// Sets launch options (app id, the line read, the new line) where Steam still has the line read
/// (one changed in Steam meanwhile stays); the app ids set, and what stopped the rest.
pub fn set_many_launch_options(client: &SteamClient, lines: &[(String, String, String)]) -> (Vec<String>, Option<String>) {
    let mut done = Vec::new();
    for chunk in lines.chunks(100) {
        let items = match chunk.iter().map(|(id, old, line)| Ok(json!([app_id_number(id)?, old, line]))).collect::<Result<Vec<Value>>>() {
            Ok(items) => Value::from(items),
            Err(e) => return (done, Some(format!("{e:#}"))),
        };
        let res = client.eval(&format!(
            r#"(async () => {{
      const store = typeof appDetailsStore !== 'undefined' ? appDetailsStore : null
      const done = []
      for (const [id, old, line] of {items}) {{
        try {{
          const now = store?.GetAppDetails?.(id)?.strLaunchOptions
          if (typeof now === 'string' && now !== old) continue
          SteamClient.Apps.SetAppLaunchOptions(id, line)
          done.push(id)
        }} catch (e) {{}}
      }}
      return done
    }})()"#
        ));
        match res {
            Ok(value) => done.extend(value.as_array().into_iter().flatten().filter_map(Value::as_u64).map(|id| id.to_string())),
            Err(e) => return (done, Some(format!("{e:#}"))),
        }
    }
    (done, None)
}

/// `""` goes back to Steam's default.
pub fn set_compat_tool(client: &SteamClient, app_id: &str, tool: &str) -> Result<()> {
    let id = app_id_number(app_id)?;
    let tool = Value::String(tool.to_string());
    client.eval(&format!("(async () => {{ SteamClient.Apps.SpecifyCompatTool({id}, {tool}); return true }})()"))?;
    Ok(())
}
