//! The messages between an extension process (`heronite-ext-host`, the
//! guest) and the app (the host): one JSON object per line, each way.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The longest line either side reads; a longer one ends the process
/// (a package's files are capped well below it).
pub const MAX_LINE: usize = 32 * 1024 * 1024;

// A guest's exit codes that tell the host how it ended; none of them is
// one a crash or a panic (101) gives.

/// The exit code of a guest whose engine was poisoned (jobs that would not
/// run out after a turn over its budget) when that turn's request failed
/// over its budget: the host counted the incident with that request.
pub const EXIT_POISONED_COUNTED: i32 = 80;
/// The exit code of a guest whose turn ran too long past its deadline for
/// the interrupt to stop it (code that catches the interrupt).
pub const EXIT_OVERRUN: i32 = 81;
/// The exit code of a guest whose engine was poisoned by a turn that
/// failed no request (a timer whose request was gone).
pub const EXIT_POISONED: i32 = 82;
/// The exit code of a guest whose engine ran out of memory where it could
/// not even fail a request.
pub const EXIT_OUT_OF_MEMORY: i32 = 83;

/// What the host sends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum HostToGuest {
    Activate {
        files: BTreeMap<String, String>,
        entry: String,
        memory_limit: usize,
        granted_modules: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        ops: Vec<String>,
    },
    Invoke {
        req_id: u64,
        handler: String,
        args: serde_json::Value,
        turn_budget_ms: u64,
    },
    Event {
        req_id: u64,
        name: String,
        payload: serde_json::Value,
        turn_budget_ms: u64,
    },
    CallReply {
        call_id: u64,
        result: Result<serde_json::Value, String>,
    },
    Cancel {
        req_id: u64,
    },
    Shutdown,
}

/// What the guest sends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum GuestToHost {
    Ready {
        exports: Vec<String>,
        heap_bytes: usize,
    },
    Call {
        call_id: u64,
        op: String,
        args: serde_json::Value,
        #[serde(default, skip_serializing_if = "is_zero")]
        req_id: u64,
    },
    InvokeResult {
        req_id: u64,
        result: Result<serde_json::Value, String>,
        heap_bytes: usize,
        /// The request failed because its turn went over its time budget
        /// (as opposed to an error the script threw).
        #[serde(default, skip_serializing_if = "is_false")]
        over_budget: bool,
    },
    Heartbeat {
        heap_bytes: usize,
    },
    Error {
        message: String,
    },
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// `message` as one line.
pub fn encode<T: Serialize>(message: &T) -> String {
    // Plain enums of strings, numbers and JSON values: writing cannot fail.
    serde_json::to_string(message).unwrap_or_default()
}

/// A line read back as a message.
pub fn decode<T: for<'de> Deserialize<'de>>(line: &str) -> Result<T, String> {
    if line.len() > MAX_LINE {
        return Err(format!("a message longer than {MAX_LINE} bytes"));
    }
    serde_json::from_str(line.trim_end()).map_err(|e| format!("not a message: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn messages_are_tagged_camel_case_lines() {
        let invoke = HostToGuest::Invoke { req_id: 7, handler: "find".into(), args: json!({ "q": 1 }), turn_budget_ms: 250 };
        let line = encode(&invoke);
        assert!(!line.contains('\n'));
        let value: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(value, json!({ "type": "invoke", "reqId": 7, "handler": "find", "args": { "q": 1 }, "turnBudgetMs": 250 }));
        assert_eq!(decode::<HostToGuest>(&line).unwrap(), invoke);

        let reply = HostToGuest::CallReply { call_id: 3, result: Err("denied".into()) };
        assert_eq!(serde_json::to_value(&reply).unwrap(), json!({ "type": "callReply", "callId": 3, "result": { "Err": "denied" } }));
        assert_eq!(decode::<HostToGuest>(&format!("{}\n", encode(&reply))).unwrap(), reply);
        assert_eq!(encode(&HostToGuest::Shutdown), r#"{"type":"shutdown"}"#);
        assert_eq!(encode(&HostToGuest::Cancel { req_id: 4 }), r#"{"type":"cancel","reqId":4}"#);

        let result = GuestToHost::InvokeResult { req_id: 7, result: Ok(json!([1, 2])), heap_bytes: 1024, over_budget: false };
        assert_eq!(
            serde_json::to_value(&result).unwrap(),
            json!({ "type": "invokeResult", "reqId": 7, "result": { "Ok": [1, 2] }, "heapBytes": 1024 })
        );
        let activate = HostToGuest::Activate {
            files: BTreeMap::from([("main.js".into(), "export {}".into())]),
            entry: "main.js".into(),
            memory_limit: 1 << 24,
            granted_modules: vec!["library".into()],
            ops: vec!["library.get".into()],
        };
        assert_eq!(decode::<HostToGuest>(&encode(&activate)).unwrap(), activate);
        let older = r#"{"type":"activate","files":{},"entry":"main.js","memoryLimit":1,"grantedModules":[]}"#;
        assert!(matches!(decode::<HostToGuest>(older).unwrap(), HostToGuest::Activate { ops, .. } if ops.is_empty()));
        let call = r#"{"type":"call","callId":1,"op":"log.info","args":null}"#;
        assert!(matches!(decode::<GuestToHost>(call).unwrap(), GuestToHost::Call { req_id: 0, .. }));
        assert!(decode::<GuestToHost>(r#"{"type":"teleport"}"#).is_err());
        assert!(decode::<GuestToHost>("not json").is_err());
    }
}
