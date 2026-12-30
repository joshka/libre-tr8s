//! `tr8s-app --mcp`: what an agent's program starts. It speaks the Model Context Protocol, a line of JSON
//! at a time, and has the running app do the work. It answers without the app too, so that the emulator can
//! be started, or started again, while the agent goes on.
//!
//! One thread reads and answers what needs no app, so that a ping or a cancellation isn't kept waiting. Another
//! makes the calls, one after the other: there is only one panel.

use super::{socket, tools};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How long calls may go on once the agent's program has hung up. It may only have piped in a few lines.
const LAST_WORDS: Duration = Duration::from_secs(2);

/// The protocol's versions that begin with `initialize`, newest first. Nothing we use differs among
/// them, but that 2025-03-26 also has several requests in one line, which programs don't send and we don't take.
const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "A Roland TR-8S drum machine, emulated: its own firmware runs in a Mac app that the user sees and hears.\n\
Work it as a person would. `operate` presses buttons and turns knobs, and returns the screen and the lights; `read_panel` only looks. \
Many functions are two buttons together: `read_guide` with `combinations` lists them all.\n\
What you change in a pattern or kit is lost at a restart unless it is stored on the device with WRITE, which replaces what was in that place. \
Ask the user before you replace or lose something of theirs: `status` says what is there.\n\
Sound plays through the user's Mac unless it is off.";

pub fn run() -> std::io::Result<()> {
    speak(std::io::stdin().lock(), std::io::stdout(), socket())
}

fn say(out: &Mutex<impl Write>, answer: Value) -> std::io::Result<()> {
    let mut out = out.lock().unwrap();
    writeln!(out, "{answer}")?;
    out.flush()
}

pub fn speak(input: impl BufRead, out: impl Write + Send + 'static, path: Option<PathBuf>) -> std::io::Result<()> {
    let out = Arc::new(Mutex::new(out));
    let calls = Arc::new(Calls::default());
    let (work, waiting) = channel::<Call>();
    let (ended, end) = channel::<()>();
    let (mut bridge, its) = (Bridge::new(path, calls.clone()), out.clone());
    std::thread::spawn(move || {
        for call in waiting {
            if bridge.make(&call).is_some_and(|answer| say(&its, answer).is_err()) {
                break;
            }
        }
        drop(ended);
    });
    for line in input.lines() {
        match read(&line?, &calls) {
            Said::Answer(answer) => say(&out, answer)?,
            Said::Call(call) => {
                if work.send(call).is_err() {
                    // Nobody hears the answers any more.
                    break;
                }
            }
            Said::Nothing => {}
        }
    }
    drop(work);
    let _ = end.recv_timeout(LAST_WORDS);
    Ok(())
}

pub struct Call {
    id: Value,
    tool: String,
    arguments: Value,
}

/// What a line from the agent's program comes to.
pub enum Said {
    Nothing,
    Answer(Value),
    Call(Call),
}

/// The calls that are wanted, first the one being made. One that is cancelled is no longer among them.
#[derive(Default)]
pub struct Calls(Mutex<(Vec<Value>, Option<(Value, UnixStream)>)>);

impl Calls {
    fn cancel(&self, id: &Value) {
        let mut calls = self.0.lock().unwrap();
        calls.0.retain(|c| c != id);
        if let Some((_, stream)) = calls.1.take_if(|c| c.0 == *id) {
            // The app takes this for the agent leaving: it stops there and lets go of everything.
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    /// Whether the call is still wanted, and if so what to cut off when that changes.
    fn begin(&self, id: &Value, stream: &UnixStream) -> bool {
        let mut calls = self.0.lock().unwrap();
        let wanted = calls.0.contains(id);
        calls.1 = stream.try_clone().ok().filter(|_| wanted).map(|s| (id.clone(), s));
        wanted
    }

    /// Whether its answer is still wanted.
    fn end(&self, id: &Value) -> bool {
        let mut calls = self.0.lock().unwrap();
        calls.1 = None;
        let at = calls.0.iter().position(|c| c == id);
        at.map(|at| calls.0.remove(at)).is_some()
    }
}

pub fn read(line: &str, calls: &Calls) -> Said {
    if line.trim().is_empty() {
        return Said::Nothing;
    }
    let failed = |id: Value, code: i32, why: String| Said::Answer(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": why } }));
    let request: Value = match serde_json::from_str(line) {
        Ok(r) => r,
        Err(e) => return failed(Value::Null, -32700, e.to_string()),
    };
    let Some(method) = request["method"].as_str() else {
        // An answer to something we never ask, or no message at all.
        let answer = request.get("result").is_some() || request.get("error").is_some();
        return if answer { Said::Nothing } else { failed(Value::Null, -32600, "Not a request".into()) };
    };
    let params = &request["params"];
    // Without a number it's news, which needs no answer.
    let Some(id) = request.get("id").cloned() else {
        if method == "notifications/cancelled" {
            calls.cancel(&params["requestId"]);
        }
        return Said::Nothing;
    };
    let result = match method {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().unwrap_or_default();
            json!({
                "protocolVersion": VERSIONS.iter().find(|v| **v == asked).unwrap_or(&VERSIONS[0]),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "tr8s-emulator", "title": "TR-8S Emulator", "version": crate::VERSION },
                "instructions": INSTRUCTIONS,
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools::list() }),
        "tools/call" => {
            let tool = params["name"].as_str().unwrap_or_default().to_string();
            if !tools::exists(&tool) {
                return failed(id, -32602, format!("There is no tool {tool:?}"));
            }
            calls.0.lock().unwrap().0.push(id.clone());
            return Said::Call(Call { id, tool, arguments: params.get("arguments").cloned().unwrap_or(json!({})) });
        }
        _ => return failed(id, -32601, format!("There is no method {method:?}")),
    };
    Said::Answer(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

pub struct Bridge {
    path: Option<PathBuf>,
    app: Option<BufReader<UnixStream>>,
    pub calls: Arc<Calls>,
}

impl Bridge {
    pub fn new(path: Option<PathBuf>, calls: Arc<Calls>) -> Bridge {
        Bridge { path, app: None, calls }
    }

    /// Has the app make a call. There is no answer to one that was cancelled.
    pub fn make(&mut self, call: &Call) -> Option<Value> {
        let (text, failed) = match self.ask(call) {
            Ok(Value::String(text)) => (text, false),
            Ok(value) => (value.to_string(), false),
            Err(why) => (why, true),
        };
        let result = json!({ "content": [{ "type": "text", "text": text }], "isError": failed });
        self.calls.end(&call.id).then(|| json!({ "jsonrpc": "2.0", "id": call.id, "result": result }))
    }

    fn ask(&mut self, call: &Call) -> Result<Value, String> {
        const AWAY: &str = "The emulator can't be reached. Either it isn't running, or it doesn't let agents in: the user turns that on under Settings > General > Agents, or starts it with --agents.";
        const CANCELLED: &str = "Cancelled.";
        let line = format!("{}\n", json!({ "tool": call.tool, "arguments": call.arguments }));
        // If the app was started again since the last call, that shows here, before it has got anything.
        let mut sent = false;
        if let Some(app) = &mut self.app {
            if !self.calls.begin(&call.id, app.get_ref()) {
                return Err(CANCELLED.into());
            }
            sent = app.get_mut().write_all(line.as_bytes()).is_ok();
        }
        if !sent {
            self.app = None;
            let mut stream = self.path.as_ref().and_then(|p| UnixStream::connect(p).ok()).ok_or(AWAY)?;
            if !self.calls.begin(&call.id, &stream) {
                return Err(CANCELLED.into());
            }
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
