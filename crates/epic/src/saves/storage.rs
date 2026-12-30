//! Epic's datastorage API. Only the listing and reservation requests carry the account
//! token. Object links are short-lived credentials too, and must not reach the journal or log.

use std::collections::BTreeMap;
use std::fs::File;

use anyhow::{anyhow, ensure, Context, Result};
use chrono::{DateTime, NaiveDateTime, Utc};
use heronite_data::DataPaths;
use heronite_i18n::tr;
use heronite_launch::cloud::{self, Files, Provider, Vault};
use serde::Deserialize;
use serde_json::{json, Value};

use super::manifest::{Manifest, MAX_MANIFEST, WINDOW};
use super::pack;
use crate::cmd::Legendary;

const BASE: &str = "https://datastorage-public-service-liveegs.live.use1a.on.epicgames.com/api/v1/access/egstore";
const BUILD: &str = "%Y.%m.%d-%H.%M.%S";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Object {
    last_modified: Option<DateTime<Utc>>,
    read_link: Option<String>,
    write_link: Option<String>,
}

#[derive(Deserialize)]
struct Listing {
    files: BTreeMap<String, Object>,
}

trait Api {
    fn list(&self) -> Result<Listing>;
    fn read(&self, link: &str, limit: usize) -> Result<Vec<u8>>;
    fn reserve(&self, names: &[&str]) -> Result<Listing>;
    fn write(&self, link: &str, file: File) -> Result<()>;
}

struct Epic {
    agent: ureq::Agent,
    url: String,
    paths: DataPaths,
    account: String,
}

impl Epic {
    fn for_game(paths: &DataPaths, app: &str, account: &str, agent: ureq::Agent) -> Self {
        // Legendary's get_user_cloud_saves appends '/' before both GET and POST.
        // Request the whole game prefix, including chunks and manifests.
        let url = format!("{BASE}/savesync/{account}/{app}/");
        Self { agent, url, paths: paths.clone(), account: account.to_owned() }
    }

    /// A comparison can stay on screen longer than a login is valid. Refresh
    /// only during a read or reservation, never retry a write on an auth error.
    fn authorization(&self, locate: impl FnOnce() -> Result<Legendary>) -> Result<String> {
        let session = || crate::playtime::session(&self.paths).filter(|(id, _)| id == &self.account);
        let (_, token) = if let Some(session) = session() {
            session
        } else {
            ensure!(crate::user::read_user_info(&self.paths).is_some_and(|u| u.account_id == self.account), "Epic account changed");
            // list-saves refreshes the whole library. Ask only for a session
            // refresh and read its account back from Legendary's locked cache.
            let out = locate()?.run_within(&["--api-timeout", "15", "get-token", "--bearer"], &[], super::LIMIT)?;
            ensure!(out.success() && out.error_lines().is_empty(), tr!("You are not logged in to Epic Games"));
            session().context(tr!("You are not logged in to Epic Games"))?
        };
        Ok(format!("bearer {token}"))
    }
}

fn response(result: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<ureq::Body> {
    match result {
        Ok(r) if r.status().is_success() && r.status() != 206 && !r.headers().contains_key("Content-Range") => Ok(r.into_body()),
        Err(ureq::Error::StatusCode(status)) => Err(anyhow!("Epic cloud HTTP {status}")),
        _ => Err(anyhow!("Epic cloud request failed")),
    }
}

impl Api for Epic {
    fn list(&self) -> Result<Listing> {
        let get = self.agent.get(&self.url).header("Authorization", self.authorization(|| Legendary::locate(&self.paths))?);
        Ok(serde_json::from_reader(response(get.call())?.into_with_config().limit(32 << 20).reader())?)
    }

    fn read(&self, link: &str, limit: usize) -> Result<Vec<u8>> {
        ensure!(link.starts_with("https://"), "Invalid Epic object link");
        response(self.agent.get(link).call())?
            .with_config()
            .limit(limit as u64)
            .read_to_vec()
            .map_err(|_| anyhow!("Incomplete Epic object"))
    }

    fn reserve(&self, names: &[&str]) -> Result<Listing> {
        let post = self
            .agent
            .post(&self.url)
            .header("Authorization", self.authorization(|| Legendary::locate(&self.paths))?)
            .header("Content-Type", "application/json");
        let body = response(post.send(serde_json::to_vec(&json!({"files": names}))?))?;
        Ok(serde_json::from_reader(body.into_with_config().limit(32 << 20).reader())?)
    }

    fn write(&self, link: &str, file: File) -> Result<()> {
        ensure!(link.starts_with("https://"), "Invalid Epic upload link");
        response(self.agent.put(link).header("If-None-Match", "*").send(file))?;
        Ok(())
    }
}

struct Storage<A> {
    api: A,
    prefix: String,
    app_id: String,
    folders: Vec<(String, String)>,
    files: BTreeMap<String, Object>,
    latest: Option<(Manifest, Option<i64>)>,
    revision: String,
}

pub(super) fn connect(paths: &DataPaths, app: &str, account: &str, attrs: &Value) -> Result<impl Provider> {
    let identifier = |s: &str| cloud::valid_component(s) && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
    ensure!(identifier(account) && identifier(app), "Invalid Epic account or game");
    let prefix = format!("savesync/{account}/{app}/");
    let agent = ureq::Agent::config_builder().timeout_global(Some(super::LIMIT)).max_redirects(0).build().into();
    let api = Epic::for_game(paths, app, account, agent);
    let folders = ["CloudSaveFolder", "CloudSaveFolder_MAC"]
        .iter()
        .filter_map(|&k| attrs[k]["value"].as_str().map(|v| (k.to_owned(), v.to_owned())))
        .collect();
    Ok(Storage { api, prefix, app_id: format!("{app}{account}"), folders, files: BTreeMap::new(), latest: None, revision: String::new() })
}

impl<A: Api> Storage<A> {
    fn read(&self, name: &str, limit: usize) -> Result<Vec<u8>> {
        let link = self.files.get(name).and_then(|o| o.read_link.as_deref()).context("Missing Epic cloud object")?;
        self.api.read(link, limit)
    }

    fn publish(&mut self, objects: &[pack::Object], check: &dyn Fn() -> Result<()>, committing: bool) -> Result<()> {
        let names: Vec<_> = objects.iter().map(|o| o.name.as_str()).collect();
        ensure!(names.iter().all(|name| !self.files.contains_key(*name)), "Epic save already exists");
        check()?;
        let links = self.api.reserve(&names)?.files;
        ensure!(links.len() == objects.len(), "Incomplete Epic upload reservation");
        if committing {
            let expected = self.revision.clone();
            ensure!(self.revision()? == expected, "Epic save changed during reservation");
        }
        for object in objects {
            let link = links.get(&object.name).and_then(|o| o.write_link.as_deref()).context("Missing Epic upload link")?;
            check()?;
            self.api.write(link, File::open(&object.path)?)?;
        }
        Ok(())
    }
}

impl<A: Api> Provider for Storage<A> {
    fn revision(&mut self) -> Result<String> {
        self.files.clear();
        self.latest = None;
        let mut manifests = Vec::new();
        for (key, object) in self.api.list()?.files {
            let name = key.strip_prefix(&self.prefix).context("Wrong Epic save account or game")?.to_owned();
            if name.starts_with("manifests/") || name.ends_with(".manifest") {
                ensure!(name.starts_with("manifests/") && name.ends_with(".manifest"), "Invalid Epic manifest name");
                let modified = object.last_modified.context("Missing Epic manifest time")?;
                manifests.push((modified, name.clone()));
            }
            self.files.insert(name, object);
        }
        // The newest *server modification* wins among versions in this account, as in Legendary.
        // The embedded date is descriptive, never a choice between this PC and the cloud.
        let mut identity = None;
        manifests.sort_unstable();
        if let Some((modified, name)) = manifests.last() {
            ensure!(manifests.iter().filter(|(time, _)| time == modified).count() == 1, "Ambiguous latest Epic save");
            let bytes = self.read(name, MAX_MANIFEST)?;
            let manifest = Manifest::parse(&bytes)?;
            ensure!(manifest.app_id == self.app_id, "Epic save belongs to a different account or game");
            let digest = ring::digest::digest(&ring::digest::SHA256, &bytes);
            let mut chunks = Vec::new();
            for key in manifest.objects() {
                let object = self.files.get(key).context("Missing Epic chunk")?;
                ensure!(object.read_link.is_some(), "Missing Epic chunk link");
                chunks.push(object.last_modified);
            }
            identity = Some((digest.as_ref().to_owned(), chunks));
            let stamp = name
                .strip_prefix("manifests/")
                .and_then(|s| s.strip_suffix(".manifest"))
                .and_then(|s| NaiveDateTime::parse_from_str(s, BUILD).ok())
                .map(|d| d.and_utc().timestamp());
            self.latest = Some((manifest, stamp));
        }
        self.revision = cloud::fingerprint(&(manifests, identity))?;
        Ok(self.revision.clone())
    }

    fn download(&self, vault: &Vault, check: &dyn Fn() -> Result<()>) -> Result<Files> {
        let Some((manifest, modified)) = &self.latest else { return Ok(Files::new()) };
        manifest.extract(vault, *modified, |key| {
            check()?;
            self.read(key, WINDOW * 2)
        })
    }

    fn upload(
        &mut self,
        vault: &Vault,
        pc: &Files,
        _: &Files,
        check: &dyn Fn() -> Result<()>,
        commit: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        let build = Utc::now().format(BUILD).to_string();
        let folders: Vec<_> = self.folders.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let objects = pack::package(vault, pc, &self.app_id, &build, &folders, check)?;
        let (manifest, chunks) = objects.split_last().context("Empty Epic upload")?;
        ensure!(!self.files.contains_key(&manifest.name), "Epic save already exists");
        let revision = self.revision.clone();
        self.publish(chunks, check, false)?;
        // Failed parts never become a playable save. Don't supersede a newer remote save
        // that appeared during packaging or the (potentially lengthy) chunk transfer.
        ensure!(self.revision()? == revision, "Epic save changed while uploading");
        // A successful PUT can still leave a missing or truncated part. Read back the chunks
        // and reconstruct the prospective save before making it visible to another client.
        let candidate = Manifest::parse(&std::fs::read(&manifest.path)?)?;
        let verified = candidate.extract(vault, None, |key| {
            check()?;
            self.read(key, WINDOW * 2)
        })?;
        ensure!(verified == *pc, "Epic upload could not be verified");
        ensure!(self.revision()? == revision, "Epic save changed during verification");
        self.publish(std::slice::from_ref(manifest), commit, true)
    }
}

#[cfg(test)]
mod tests;
