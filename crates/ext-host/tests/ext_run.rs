//! One extension reads what another publishes and runs one of its commands,
//! each in a process of its own.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use heronite_ext::supervisor::{InvokeOptions, SupervisorConfig};
use heronite_ext::{ExtManager, MemorySecretBackend, NoopLibraryHost, MANIFEST_FILE};
use serde_json::json;

const PROVIDER: &str = r#"
api = 1
id = "provider-ext"
name = "Provider"
version = "1.0.0"
author = "Tests"
main = "main.js"

[permissions.extensions]
run = ["consumer-ext"]

[[data]]
key = "ready"
scope = "global"
type = "bool"
expose = true

[[contributes.commands]]
id = "refresh"
label = "Refresh"
expose = true

[[contributes.commands]]
id = "quiet"
label = "Quiet"
expose = true
"#;

const PROVIDER_MAIN: &str = r#"
export async function onCommand({ command, args, from }, ctx) {
  if (command === "quiet") return;
  await ctx.call("data.set", { key: "ready", value: true });
  let chain = "ran";
  try { await ctx.call("ext.run", { extension: "consumer-ext", command: "go" }); }
  catch (e) { chain = String(e.message || e); }
  return { command, args, from, chain };
}
"#;

const CONSUMER: &str = r#"
api = 1
id = "consumer-ext"
name = "Consumer"
version = "1.0.0"
author = "Tests"
main = "main.js"

[permissions.extensions]
read = ["provider-ext"]
run = ["provider-ext"]
"#;

const CONSUMER_MAIN: &str = r#"
export async function onCommand({ command }, ctx) {
  if (command === "quiet") return await ctx.call("ext.run", { extension: "provider-ext", command: "quiet" });
  const before = await ctx.call("data.read", { extension: "provider-ext", key: "ready" });
  const answer = await ctx.call("ext.run", { extension: "provider-ext", command: "refresh", args: { n: 2 } });
  const after = await ctx.call("data.read", { extension: "provider-ext", key: "ready" });
  return { before, answer, after };
}
"#;

/// A folder of its own under the system's temporary folder, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("heronite-ext-run-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn folder(root: &Path, id: &str, manifest: &str, main: &str) -> PathBuf {
    let dir = root.join(id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(MANIFEST_FILE), manifest).unwrap();
    std::fs::write(dir.join("main.js"), main).unwrap();
    dir
}

#[test]
fn an_extension_reads_and_runs_what_another_exposes() {
    let scratch = Scratch::new();
    let mut config = SupervisorConfig::new(env!("CARGO_BIN_EXE_heronite-ext-host"));
    config.sandboxed = false;
    config.grace = Duration::from_millis(500);
    config.tick = Duration::from_millis(20);
    let manager = ExtManager::with_secrets(scratch.0.join("root"), config, Arc::new(NoopLibraryHost), Arc::new(MemorySecretBackend::new()));
    manager.register_dev(&folder(&scratch.0, "provider-ext", PROVIDER, PROVIDER_MAIN)).unwrap();
    manager.register_dev(&folder(&scratch.0, "consumer-ext", CONSUMER, CONSUMER_MAIN)).unwrap();

    let got = manager.invoke("consumer-ext", "onCommand", json!({ "command": "go" }), InvokeOptions::command()).unwrap();
    assert_eq!(got["before"], json!(null), "nothing published yet");
    assert_eq!(got["after"], json!(true));
    let answer = &got["answer"];
    assert_eq!((&answer["command"], &answer["args"], &answer["from"]), (&json!("refresh"), &json!({ "n": 2 }), &json!("consumer-ext")));
    let chain = answer["chain"].as_str().unwrap();
    assert!(chain.contains("ext.run cannot be called from a command another extension ran"), "{chain}");

    let quiet = manager.invoke("consumer-ext", "onCommand", json!({ "command": "quiet" }), InvokeOptions::command()).unwrap();
    assert_eq!(quiet, json!(null), "a command that returns nothing answers null");
    let stats = manager.supervisor().stats("provider-ext").unwrap();
    assert_eq!((stats.invocations, stats.failures_in_a_row), (2, 0), "the command ran in the provider's own process");
    manager.supervisor().shutdown_all();
}
