//! Galaxy's per-game cloudstorage API, the same objects as gogdl 1.3. The listing hashes
//! compressed objects. Compare the actual decompressed saves, not a gzip implementation's output.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read, Seek, Write};
use std::time::Duration;

use anyhow::{anyhow, ensure, Context, Result};
use chrono::{DateTime, SecondsFormat, Utc};
use flate2::{
    read::{MultiGzDecoder, ZlibDecoder},
    write::GzEncoder,
    Compression,
};
use heronite_data::{json_store, DataPaths};
use heronite_i18n::tr;
use heronite_launch::cloud::{self, Files, Provider, Vault};
use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::{bearer, percent_encode};
use crate::cmd::Gogdl;
use crate::user;

const USER_AGENT: &str = "GOGGalaxyCommunicationService/2.0.13.27 (Windows_32bit) dont_sync_marker/true installation_source/gog";
const DONT_SYNC: &str = "aadd86936a80ee8a369579c3926f1b3c";
const LIMIT: Duration = Duration::from_secs(45);
const MAX_WIRE_SIZE: u64 = 5 << 30;

#[derive(Deserialize, Serialize)]
struct Object {
    name: String,
    hash: String,
    last_modified: String,
}

type Listing = BTreeMap<String, Object>;

pub(super) struct Storage {
    agent: ureq::Agent,
    url: String,
    token: String,
    refresh: Box<dyn Fn() -> Result<String>>,
    locations: BTreeSet<String>,
    files: Listing,
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(LIMIT)).max_redirects(0).user_agent(USER_AGENT).build().into()
}

fn secret(doc: &Value, client: &str) -> Option<String> {
    if doc["clientId"].as_str()? != client {
        return None;
    }
    doc["clientSecret"].as_str().filter(|s| !s.is_empty()).map(str::to_owned)
}

fn game_secret(paths: &DataPaths, gogdl: &Gogdl, app: &str, install: &str, client: &str) -> Result<String> {
    for path in [gogdl.manifest_file(app), heronite_launch::gog::info_file(install, app).into()] {
        if let Some(key) = json_store::read_value(&path).ok().and_then(|v| secret(&v, client)) {
            return Ok(key);
        }
    }
    // Imported installations can lack gogdl's build manifest.
    let token = user::credentials_within(paths, gogdl, LIMIT)?.access_token;
    let builds = crate::api::get_json(&format!("https://content-system.gog.com/products/{app}/os/windows/builds?generation=2"), &token)?;
    let link = builds.pointer("/items/0/link").and_then(Value::as_str).context("No GOG build manifest")?;
    ensure!(link.starts_with("https://"), "Invalid GOG build link");
    let bytes =
        agent().get(link).call().map_err(|_| anyhow!("GOG build unavailable"))?.body_mut().with_config().limit(16 << 20).read_to_vec()?;
    let doc: Value =
        serde_json::from_slice(&bytes).or_else(|_| serde_json::from_reader(ZlibDecoder::new(bytes.as_slice()).take(32 << 20)))?;
    secret(&doc, client).context("GOG build has no matching cloud client")
}

fn authenticate(gogdl: &Gogdl, client: &str, secret: &str, account: &str) -> Result<String> {
    let out = gogdl.run_within(&["auth", "--client-id", client, "--client-secret", secret], LIMIT)?;
    ensure!(out.success() && out.error_lines().is_empty(), tr!("You are not logged in to GOG"));
    let creds = user::parse_credentials(&out.stdout)?;
    ensure!(creds.user_id == account, "GOG account changed");
    Ok(creds.access_token)
}

impl Storage {
    pub(super) fn connect(
        paths: &DataPaths,
        gogdl: &Gogdl,
        app: &str,
        install: &str,
        client: &str,
        account: &str,
        locations: BTreeSet<String>,
    ) -> Result<Self> {
        ensure!([app, account, client].iter().all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())), "Invalid GOG id");
        let key = game_secret(paths, gogdl, app, install, client)?;
        let url = format!("https://cloudstorage.gog.com/v1/{account}/{client}");
        let (gogdl, client, account) = (gogdl.clone(), client.to_owned(), account.to_owned());
        let refresh = Box::new(move || authenticate(&gogdl, &client, &key, &account));
        let token = refresh()?;
        Ok(Self { agent: agent(), url, token, refresh, locations, files: Listing::new() })
    }

    fn url(&self, name: &str) -> String {
        format!("{}/{}", self.url, name.split('/').map(percent_encode).collect::<Vec<_>>().join("/"))
    }

    fn list(&mut self) -> Result<Listing> {
        // The player may leave a comparison open past the token's expiry.
        // Only retry the listing, once, after rechecking the scoped account.
        let get =
            |token: &str| self.agent.get(&self.url).header("Accept", "application/json").header("Authorization", bearer(token)).call();
        let response = match get(&self.token) {
            Err(ureq::Error::StatusCode(401)) => {
                self.token = (self.refresh)()?;
                get(&self.token)
            }
            other => other,
        };
        let mut response = match response {
            Err(ureq::Error::StatusCode(404)) => return Ok(Listing::new()),
            other => other?,
        };
        ensure!(!response.headers().contains_key("Content-Range"), "Partial GOG listing");
        if response.status() == 204 && response.headers().get("x-container-object-count").is_some_and(|v| v == "0") {
            return Ok(Listing::new());
        }
        ensure!(response.status() == 200, "Unexpected GOG cloud response");
        let objects: Vec<Object> = serde_json::from_reader(response.body_mut().with_config().limit(32 << 20).reader())?;
        if let Some(count) = response.headers().get("x-container-object-count") {
            ensure!(count.to_str()?.parse::<usize>()? == objects.len(), "Incomplete GOG listing");
        }
        ensure!(objects.len() < 10_000, "GOG listing may be paginated");
        let mut files = Listing::new();
        for mut object in objects {
            object.hash.make_ascii_lowercase();
            let (dir, rel) = object.name.split_once('/').context("Malformed GOG object name")?;
            // Prefix matching would include another location such as saves-old for saves.
            if !self.locations.contains(dir) {
                continue;
            }
            ensure!(cloud::valid_relative(rel), "Unsafe GOG object name");
            ensure!(object.hash.len() == 32 && object.hash.bytes().all(|b| b.is_ascii_hexdigit()), "Invalid GOG object hash");
            ensure!(files.insert(object.name.clone(), object).is_none(), "Duplicate GOG object");
        }
        Ok(files)
    }

    fn hashes(files: &Listing) -> BTreeMap<String, String> {
        files.iter().map(|(name, object)| (name.clone(), object.hash.clone())).collect()
    }

    fn unchanged(&mut self, expected: &BTreeMap<String, String>) -> Result<()> {
        ensure!(&Self::hashes(&self.list()?) == expected, "GOG saves changed during sync");
        Ok(())
    }
}

impl Provider for Storage {
    fn revision(&mut self) -> Result<String> {
        self.files = self.list()?;
        cloud::fingerprint(&self.files)
    }

    fn download(&self, vault: &Vault, check: &dyn Fn() -> Result<()>) -> Result<Files> {
        // The ETag covers the original compressed representation. Transparent gzip
        // decoding would make it impossible to verify the bytes against the listing.
        let reader = ureq_raw::AgentBuilder::new()
            .user_agent(USER_AGENT)
            .redirects(0)
            .timeout_connect(LIMIT)
            .timeout_read(LIMIT)
            .timeout_write(LIMIT)
            .build();
        let mut result = Files::new();
        for (name, object) in &self.files {
            if object.hash == DONT_SYNC {
                continue;
            }
            check()?;
            let response = reader
                .get(&self.url(name))
                .set("Authorization", &bearer(&self.token))
                .set("Accept-Encoding", "gzip")
                .set("If-Match", &format!("\"{}\"", object.hash))
                .call()
                .map_err(|_| anyhow!("Could not download GOG object"))?;
            let tag = response.header("etag").context("Missing GOG object hash")?.trim_matches('"');
            ensure!(
                response.status() == 200 && !response.has("Content-Range") && tag.eq_ignore_ascii_case(&object.hash),
                "Incomplete or changed GOG object"
            );
            let modified = response
                .header("x-object-meta-locallastmodified")
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                .map(|t| t.timestamp());
            let encoding = response.header("content-encoding").unwrap_or("identity").to_ascii_lowercase();
            ensure!(matches!(encoding.as_str(), "gzip" | "identity"), "Unsupported GOG compression");
            let mut input = response.into_reader();
            let mut wire = vault.stage()?;
            let mut digest = Md5::new();
            let mut size = 0;
            let mut next_check = 8 << 20;
            let mut buf = [0; 64 * 1024];
            loop {
                let n = input.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                size += n as u64;
                if size >= next_check {
                    check()?;
                    next_check = size + (8 << 20);
                }
                ensure!(size <= MAX_WIRE_SIZE, "GOG save object is too large");
                digest.update(&buf[..n]);
                wire.write_all(&buf[..n])?;
            }
            ensure!(format!("{:x}", digest.finalize()) == object.hash, "GOG object content changed");
            wire.rewind()?;
            let file = if encoding == "gzip" {
                vault.put(MultiGzDecoder::new(wire), modified)?
            } else {
                if size >= 2 {
                    let mut magic = [0; 2];
                    wire.read_exact(&mut magic)?;
                    ensure!(magic != [0x1f, 0x8b], "Missing GOG compression header");
                    wire.rewind()?;
                }
                vault.put(wire, modified)?
            };
            result.insert(name.clone(), file);
        }
        Ok(result)
    }

    fn check_pc(&self, pc: &Files) -> Result<()> {
        let markers: BTreeSet<_> = self.files.iter().filter(|(_, o)| o.hash == DONT_SYNC).map(|(key, _)| key.to_lowercase()).collect();
        ensure!(pc.keys().all(|k| !markers.contains(&k.to_lowercase())), tr!("GOG has disabled sync for a file in this folder."));
        Ok(())
    }

    fn upload(
        &mut self,
        vault: &Vault,
        pc: &Files,
        cloud: &Files,
        check: &dyn Fn() -> Result<()>,
        commit: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        let mut expected = Self::hashes(&self.files);
        for (name, item) in pc {
            if cloud.get(name) == Some(item) {
                continue;
            }
            check()?;
            let mut gzip = GzEncoder::new(vault.stage()?, Compression::new(6));
            vault.copy_checked(item, &mut gzip)?;
            let mut body = gzip.finish()?;
            body.rewind()?;
            let mut hash = Md5::new();
            io::copy(&mut body, &mut hash)?;
            body.rewind()?;
            let etag = format!("{:x}", hash.finalize());
            let mut put = self
                .agent
                .put(self.url(name))
                .config()
                .timeout_global(Some(LIMIT + Duration::from_secs(body.as_file().metadata()?.len() / (128 * 1024))))
                .build()
                .header("X-Object-Meta-User-Agent", USER_AGENT)
                .header("Content-Encoding", "gzip")
                .header("ETag", &etag);
            if let Some(time) = item.modified.and_then(|t| DateTime::<Utc>::from_timestamp(t, 0)) {
                put = put.header("X-Object-Meta-LocalLastModified", time.to_rfc3339_opts(SecondsFormat::Secs, false));
            }
            put = match self.files.get(name) {
                Some(existing) => put.header("If-Match", format!("\"{}\"", existing.hash)),
                None => put.header("If-None-Match", "*"),
            };
            check()?;
            self.unchanged(&expected)?;
            commit()?;
            ensure!(put.header("Authorization", bearer(&self.token)).send(body.as_file())?.status().is_success(), "GOG upload failed");
            expected.insert(name.clone(), etag);
        }
        // An acknowledged PUT alone is insufficient permission to delete the previous slots.
        if cloud.keys().any(|k| !pc.contains_key(k)) {
            self.files = self.list()?;
            ensure!(Self::hashes(&self.files) == expected, "Incomplete GOG upload");
            let readback = self.download(vault, check)?;
            ensure!(pc.iter().all(|(key, item)| readback.get(key) == Some(item)), "Unverified GOG upload");
        }
        for name in cloud.keys().filter(|k| !pc.contains_key(*k)) {
            check()?;
            self.unchanged(&expected)?;
            commit()?;
            let response = self
                .agent
                .delete(self.url(name))
                .header("Authorization", bearer(&self.token))
                .header("If-Match", format!("\"{}\"", self.files[name].hash))
                .call()?;
            ensure!(response.status().is_success(), "GOG delete failed");
            expected.remove(name);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
