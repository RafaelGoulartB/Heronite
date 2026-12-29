//! A fake Steam client: the HTTP and WebSocket debugger of its interface.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

/// A client's message: one masked text frame.
fn read_client_frame(reader: &mut BufReader<TcpStream>) -> io::Result<String> {
    let mut head = [0u8; 2];
    reader.read_exact(&mut head)?;
    assert_eq!(head[0], 0x81, "one whole text frame");
    assert!(head[1] & 0x80 != 0, "a client masks its frames");
    let len = match head[1] & 0x7f {
        126 => {
            let mut b = [0u8; 2];
            reader.read_exact(&mut b)?;
            u64::from(u16::from_be_bytes(b))
        }
        127 => {
            let mut b = [0u8; 8];
            reader.read_exact(&mut b)?;
            u64::from_be_bytes(b)
        }
        n => u64::from(n),
    };
    let mut mask = [0u8; 4];
    reader.read_exact(&mut mask)?;
    let mut payload = vec![0u8; len as usize];
    reader.read_exact(&mut payload)?;
    payload.iter_mut().enumerate().for_each(|(i, b)| *b ^= mask[i % 4]);
    Ok(String::from_utf8(payload).unwrap())
}

pub type Reply = Box<dyn Fn(&str) -> Value + Send + Sync>;

pub struct FakeSteam {
    pub addr: String,
    pub expressions: Arc<Mutex<Vec<String>>>,
}

fn server_frame(payload: &[u8]) -> Vec<u8> {
    let mut f = vec![0x81];
    match payload.len() {
        n if n < 126 => f.push(n as u8),
        n if n <= u16::MAX as usize => {
            f.push(126);
            f.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            f.push(127);
            f.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    f.extend_from_slice(payload);
    f
}

/// A Steam client whose debugger answers each expression with `reply`.
pub fn start(reply: Reply) -> FakeSteam {
    start_on(TcpListener::bind("127.0.0.1:0").unwrap(), reply)
}

/// Like [`start`], on a listener the test opened.
pub fn start_on(listener: TcpListener, reply: Reply) -> FakeSteam {
    let addr = listener.local_addr().unwrap().to_string();
    let expressions = Arc::new(Mutex::new(Vec::new()));
    let seen = expressions.clone();
    let reply = Arc::new(reply);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (seen, reply) = (seen.clone(), reply.clone());
            std::thread::spawn(move || {
                let mut writer = stream.try_clone().unwrap();
                let mut reader = BufReader::new(stream);
                let mut request = String::new();
                reader.read_line(&mut request).unwrap();
                let mut key_seen = false;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    key_seen |= line.starts_with("Sec-WebSocket-Key");
                    if line.trim().is_empty() {
                        break;
                    }
                }
                if request.starts_with("GET /json ") {
                    let body = json!([
                        {"title": "Steam Big Picture Mode", "webSocketDebuggerUrl": "ws://10.9.9.9:8080/devtools/page/X"},
                        {"title": "SharedJSContext", "webSocketDebuggerUrl": "ws://10.9.9.9:8080/devtools/page/SJS"},
                    ])
                    .to_string();
                    write!(writer, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
                    return;
                }
                assert!(request.starts_with("GET /devtools/page/SJS "), "{request}");
                assert!(key_seen);
                writer.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n").unwrap();
                let Ok(text) = read_client_frame(&mut reader) else { return };
                let req: Value = serde_json::from_str(&text).unwrap();
                let expr = req.pointer("/params/expression").and_then(Value::as_str).unwrap().to_string();
                assert_eq!(req.pointer("/params/awaitPromise"), Some(&json!(true)));
                seen.lock().unwrap().push(expr.clone());
                let value = reply(&expr);
                writer.write_all(&server_frame(br#"{"method":"Runtime.consoleAPICalled"}"#)).unwrap();
                let response = match value.get("throw").and_then(Value::as_str) {
                    Some(msg) => {
                        json!({"id": 1, "result": {"result": {}, "exceptionDetails": {"text": "Uncaught", "exception": {"description": msg}}}})
                    }
                    None => json!({"id": 1, "result": {"result": {"type": "object", "value": value}}}),
                };
                writer.write_all(&server_frame(response.to_string().as_bytes())).unwrap();
            });
        }
    });
    FakeSteam { addr, expressions }
}
