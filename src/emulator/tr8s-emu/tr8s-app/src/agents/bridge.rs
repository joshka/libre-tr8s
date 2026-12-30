//! `tr8s-app --mcp`: what an agent's program starts. It speaks the Model Context Protocol, a line of JSON
//! at a time, and has the running app do the work. It answers without the app too, so that the emulator can
//! be started, or started again, while the agent goes on.

use super::{socket, tools};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

/// The protocol's versions that begin with `initialize`, newest first. Nothing we use differs among them.
const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "A Roland TR-8S drum machine, emulated: its own firmware runs in a Mac app that the user sees and hears.\n\
Work it as a person would. `operate` presses buttons and turns knobs, and returns the screen and the lights; `read_panel` only looks. \
Many functions are two buttons together: `read_guide` with `combinations` lists them all.\n\
What you change in a pattern or kit is lost at a restart unless it is stored on the device with WRITE, which replaces what was in that place. \
Ask the user before you replace or lose something of theirs: `status` says what is there.\n\
Sound plays through the user's Mac unless it is off.";

pub fn run() -> std::io::Result<()> {
    let mut bridge = Bridge { path: socket(), app: None };
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        if let Some(answer) = bridge.answer(&line?) {
            writeln!(out, "{answer}")?;
            out.flush()?;
        }
    }
    Ok(())
}

pub struct Bridge {
    pub path: Option<PathBuf>,
    pub app: Option<BufReader<UnixStream>>,
}

impl Bridge {
    pub fn answer(&mut self, line: &str) -> Option<Value> {
        if line.trim().is_empty() {
            return None;
        }
        let failed = |id: Value, code: i32, why: String| Some(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": why } }));
        let request: Value = match serde_json::from_str(line) {
            Ok(r) => r,
            Err(e) => return failed(Value::Null, -32700, e.to_string()),
        };
        let Some(method) = request["method"].as_str() else {
            // An answer to something we never ask, or no message at all.
            let answer = request.get("result").is_some() || request.get("error").is_some();
            return if answer { None } else { failed(Value::Null, -32600, "Not a request".into()) };
        };
        // Without a number it's news, which needs no answer.
        let id = request.get("id")?.clone();
        let params = &request["params"];
        let result = match method {
            "initialize" => {
                let asked = params["protocolVersion"].as_str().unwrap_or_default();
                json!({
                    "protocolVersion": VERSIONS.iter().find(|v| **v == asked).unwrap_or(&VERSIONS[0]),
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "tr8s-emulator", "title": "TR-8S Emulator", "version": env!("CARGO_PKG_VERSION") },
                    "instructions": INSTRUCTIONS,
                })
            }
            "ping" => json!({}),
            "tools/list" => json!({ "tools": tools::list() }),
            "tools/call" => {
                let name = params["name"].as_str().unwrap_or_default();
                if !tools::exists(name) {
                    return failed(id, -32602, format!("There is no tool {name:?}"));
                }
                let arguments = params.get("arguments").cloned().unwrap_or(json!({}));
                let (text, failed) = match self.call(name, &arguments) {
                    Ok(Value::String(text)) => (text, false),
                    Ok(value) => (value.to_string(), false),
                    Err(why) => (why, true),
                };
                json!({ "content": [{ "type": "text", "text": text }], "isError": failed })
            }
            _ => return failed(id, -32601, format!("There is no method {method:?}")),
        };
        Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
    }

    fn call(&mut self, tool: &str, arguments: &Value) -> Result<Value, String> {
        const AWAY: &str = "The emulator can't be reached. Either it isn't running, or it doesn't let agents in: the user turns that on under Settings > General > Agents, or starts it with --agents.";
        let line = format!("{}\n", json!({ "tool": tool, "arguments": arguments }));
        // If the app was started again since the last call, that shows here, before it has got anything.
        let sent = self.app.as_mut().is_some_and(|app| app.get_mut().write_all(line.as_bytes()).is_ok());
        if !sent {
            self.app = None;
            let mut stream = self.path.as_ref().and_then(|p| UnixStream::connect(p).ok()).ok_or(AWAY)?;
            stream.write_all(line.as_bytes()).map_err(|_| AWAY)?;
            self.app = Some(BufReader::new(stream));
        }
        let mut answer = String::new();
        let read = self.app.as_mut().unwrap().read_line(&mut answer);
        if read.is_err() || !answer.ends_with('\n') {
            self.app = None;
            return Err("The emulator quit or stopped letting agents in before it answered. The call may have been carried out in part.".into());
        }
        let mut answer: Value = serde_json::from_str(&answer).map_err(|e| e.to_string())?;
        match answer["error"].as_str() {
            Some(why) => Err(why.into()),
            None => Ok(answer["ok"].take()),
        }
    }
}
