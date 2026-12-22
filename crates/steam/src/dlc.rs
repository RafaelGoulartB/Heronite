//! The DLC the account owns, read from the running client.

use std::collections::BTreeMap;

use anyhow::{bail, Result};
use heronite_data::steam_dlc::SteamDlc;
use heronite_shortcuts::steam_client::SteamClient;
use serde_json::Value;

/// Games asked for at once. One may take up to 3 s to not answer, and the client is given 10 s.
const CHUNK: usize = 40;

/// The DLC of each of `app_ids`. A game the client has no details of yet is left out: it must not pass for one without DLC.
pub fn read(client: &SteamClient, app_ids: &[String]) -> Result<BTreeMap<String, Vec<SteamDlc>>> {
    let ids: Vec<u32> = app_ids.iter().filter_map(|id| id.parse().ok()).collect();
    let mut out = BTreeMap::new();
    for chunk in ids.chunks(CHUNK) {
        let value = client.eval(&format!(
            r#"(async () => {{
      const one = (id) => new Promise((resolve) => {{
        let done = false
        let reg = null
        const finish = (d) => {{ if (!done) {{ done = true; reg?.unregister(); resolve(d) }} }}
        reg = SteamClient.Apps.RegisterForAppDetails(id, finish)
        if (done) reg.unregister()
        setTimeout(() => finish(null), 3000)
      }})
      const ids = {ids}
      const got = await Promise.all(ids.map(one))
      const out = {{}}
      ids.forEach((id, i) => {{
        const list = got[i]?.vecDLC
        if (Array.isArray(list)) out[id] = list.map((d) => ({{
          appId: String(d.unAppID),
          name: d.strName ?? '',
          installed: d.strState === 'installed',
          enabled: !!d.bEnabled,
          size: Number(d.lDiskUsageBytes ?? 0),
          added: d.rtPurchaseDate ?? 0,
          header: d.strHeaderFilename ?? '',
        }}))
      }})
      return out
    }})()"#,
            ids = Value::from(chunk.to_vec())
        ))?;
        for (id, list) in value.as_object().into_iter().flatten() {
            out.insert(id.clone(), list.as_array().into_iter().flatten().filter_map(dlc_of).collect());
        }
        // Right after it starts, the client answers for no game at all.
        if out.is_empty() && ids.len() > 1 {
            bail!("the Steam client has no details of the games yet");
        }
    }
    Ok(out)
}

fn dlc_of(d: &Value) -> Option<SteamDlc> {
    let text = |key: &str| d.get(key).and_then(Value::as_str).unwrap_or_default().trim().to_string();
    let flag = |key: &str| d.get(key).and_then(Value::as_bool).unwrap_or(false);
    let (app_id, name) = (text("appId"), text("name"));
    if app_id.is_empty() || name.is_empty() {
        return None;
    }
    Some(SteamDlc {
        app_id,
        name,
        installed: flag("installed"),
        enabled: flag("enabled"),
        size_bytes: d.get("size").and_then(Value::as_f64).unwrap_or(0.) as u64,
        added_at: d.get("added").and_then(Value::as_i64).filter(|t| *t > 0),
        // A file name, or a path under the DLC's folder; never one that leaves it.
        header: Some(text("header")).filter(|h| !h.is_empty() && !h.contains("..") && !h.contains(':')),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_shortcuts::steam_client::testing::start;
    use serde_json::json;

    #[test]
    fn a_game_without_an_answer_is_not_one_without_dlc() {
        let fake = start(Box::new(|_: &str| {
            json!({
                "10": [
                    {"appId": "11", "name": "Map Pack ", "installed": true, "enabled": true, "size": 69550800, "added": 1584884321, "header": "header.jpg"},
                    {"appId": "12", "name": "", "installed": false},
                    {"appId": "13", "name": "Skin", "enabled": true, "size": 0, "added": 0, "header": ""}
                ],
                "20": []
            })
        }));
        let got = read(&SteamClient::new(&fake.addr), &["10".into(), "20".into(), "30".into(), "not-an-id".into()]).unwrap();
        assert_eq!(got.keys().collect::<Vec<_>>(), ["10", "20"]);
        assert!(got["20"].is_empty());
        let pack = &got["10"][0];
        assert_eq!((pack.name.as_str(), pack.size_bytes, pack.added_at), ("Map Pack", 69550800, Some(1584884321)));
        assert_eq!(got["10"].len(), 2, "one without a name is left out");
        assert_eq!((got["10"][1].added_at, got["10"][1].header.as_ref()), (None, None));
        assert!(fake.expressions.lock().unwrap()[0].contains("[10,20,30]"));
    }

    #[test]
    fn a_client_still_starting_is_an_error_not_an_empty_library() {
        let fake = start(Box::new(|_: &str| json!({})));
        let client = SteamClient::new(&fake.addr);
        assert!(read(&client, &["10".into(), "20".into()]).is_err());
        assert!(read(&client, &["10".into()]).unwrap().is_empty(), "one game may just be unknown to the account");
    }
}
