//! Lets agents use the emulator, once the user has allowed it.
//!
//! An agent's program starts `tr8s-app --mcp`, which speaks the Model Context Protocol with it
//! (`bridge.rs`) and passes each call on to the running app over a socket in the app's folder. Only the
//! user's own account can open that folder. The app does the work (`tools.rs`) by the same ways as its
//! buttons and menus.

pub mod bridge;
mod tools;

use crate::hands::By;
use crate::{App, keeper};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const ALLOWED: &str = "agents allowed";
/// Longer than any call.
const LONGEST_LINE: u64 = 1 << 20;
/// How long the window's thread may take before a call gives up on it. A file dialog can hold it up.
const PATIENCE: Duration = Duration::from_secs(10);

/// Where the app listens. TR8S_AGENTS names another place, for a second copy of the app.
fn socket() -> Option<PathBuf> {
    std::env::var_os("TR8S_AGENTS").map(PathBuf::from).or_else(|| Some(keeper::folder()?.join("agents/socket")))
}

/// Work for the window's thread. It returns whether there is something new to draw.
pub type Job = Box<dyn FnOnce(&mut App) -> bool + Send>;

/// The way to the app's state from another thread.
#[derive(Clone)]
struct Door {
    send: Arc<dyn Fn(Job) + Send + Sync>,
    open: Arc<AtomicBool>,
    /// Whether the one it was opened for has left. Nothing more is done for them then.
    gone: Arc<AtomicBool>,
}

impl Door {
    fn job<T: Send + 'static>(&self, draw: bool, f: impl FnOnce(&mut App) -> T + Send + 'static) -> Result<T, String> {
        const WAITING: u8 = 0;
        const STARTED: u8 = 1;
        const GIVEN_UP: u8 = 2;
        if self.gone.load(Ordering::SeqCst) {
            return Err("The agent has gone.".into());
        }
        let (tx, rx) = channel();
        let state = Arc::new(AtomicU8::new(WAITING));
        let (open, its) = (self.open.clone(), state.clone());
        (self.send)(Box::new(move |app| {
            let go = open.load(Ordering::SeqCst) && its.compare_exchange(WAITING, STARTED, Ordering::SeqCst, Ordering::SeqCst).is_ok();
            if go {
                let _ = tx.send(f(app));
            }
            go && draw
        }));
        let closed = || "The emulator is closing, or the user has stopped letting agents use it.".to_string();
        match rx.recv_timeout(PATIENCE) {
            Ok(done) => Ok(done),
            // Not begun, and now it never will.
            Err(RecvTimeoutError::Timeout) if state.compare_exchange(WAITING, GIVEN_UP, Ordering::SeqCst, Ordering::SeqCst).is_ok() => {
                Err("The emulator's window is busy, perhaps with a file dialog. Nothing was done.".into())
            }
            // A restart first saves the memory, which can take a while.
            Err(RecvTimeoutError::Timeout) => rx.recv().map_err(|_| closed()),
            Err(RecvTimeoutError::Disconnected) => Err(closed()),
        }
    }

    /// Does something with the app on the window's thread.
    fn act<T: Send + 'static>(&self, f: impl FnOnce(&mut App) -> T + Send + 'static) -> Result<T, String> {
        self.job(true, f)
    }

    /// The same for something that changes nothing the window shows.
    fn look<T: Send + 'static>(&self, f: impl FnOnce(&mut App) -> T + Send + 'static) -> Result<T, String> {
        self.job(false, f)
    }
}

/// Listens for agents until it is dropped, which also cuts off those that are there.
pub struct Server {
    path: PathBuf,
    open: Arc<AtomicBool>,
    here: Arc<Mutex<Vec<(u32, UnixStream)>>>,
}

impl Server {
    fn start(path: PathBuf, send: impl Fn(Job) + Send + Sync + 'static) -> Result<Server, String> {
        let listener = listen(&path)?;
        let server = Server { path, open: Arc::new(AtomicBool::new(true)), here: Default::default() };
        let door = Door { send: Arc::new(send), open: server.open.clone(), gone: Default::default() };
        let here = server.here.clone();
        std::thread::spawn(move || {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            for stream in listener.incoming() {
                let stream = match stream {
                    Ok(stream) => stream,
                    // Too many open files, say. It may pass.
                    Err(_) if door.open.load(Ordering::SeqCst) => {
                        std::thread::sleep(Duration::from_millis(200));
                        continue;
                    }
                    Err(_) => break,
                };
                let Ok(copy) = stream.try_clone() else { continue };
                let id = NEXT.fetch_add(1, Ordering::Relaxed);
                {
                    let mut here = here.lock().unwrap();
                    // Dropping the server closes this before it cuts off the ones in the list.
                    if !door.open.load(Ordering::SeqCst) {
                        break;
                    }
                    here.push((id, copy));
                }
                let (door, here) = (door.clone(), here.clone());
                std::thread::spawn(move || {
                    serve(stream, &tools::Session { door: Door { gone: Default::default(), ..door.clone() }, id });
                    here.lock().unwrap().retain(|h| h.0 != id);
                    // Whatever it still held must not stick.
                    let _ = door.act(move |app| app.drop_by(By::Agent(id)));
                });
            }
        });
        Ok(server)
    }

    pub fn connected(&self) -> usize {
        self.here.lock().unwrap().len()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.open.store(false, Ordering::SeqCst);
        // Wakes the listener, which then ends.
        let _ = UnixStream::connect(&self.path);
        let _ = std::fs::remove_file(&self.path);
        for (_, stream) in self.here.lock().unwrap().drain(..) {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

/// Opens the socket in a folder that only this account can look into.
fn listen(path: &Path) -> Result<UnixListener, String> {
    let folder = path.parent().filter(|f| !f.as_os_str().is_empty()).ok_or("the socket needs a folder")?;
    if !folder.exists() {
        if let Some(above) = folder.parent() {
            std::fs::create_dir_all(above).map_err(|e| e.to_string())?;
        }
        std::fs::DirBuilder::new().mode(0o700).create(folder).map_err(|e| e.to_string())?;
    }
    let mode = std::fs::metadata(folder).map_err(|e| e.to_string())?.permissions().mode();
    if mode & 0o077 != 0 {
        return Err(format!("others can open {}", folder.display()));
    }
    match UnixListener::bind(path) {
        Err(e) if e.kind() == ErrorKind::AddrInUse => {
            if UnixStream::connect(path).is_ok() {
                return Err("another copy of the emulator has them".into());
            }
            // Left behind by one that crashed.
            std::fs::remove_file(path).and_then(|()| UnixListener::bind(path)).map_err(|e| e.to_string())
        }
        done => done.map_err(|e| e.to_string()),
    }
}

/// Answers calls, a line of JSON each: `{"tool", "arguments"}` gets `{"ok"}` or `{"error"}`.
fn serve(stream: UnixStream, session: &tools::Session) {
    let Ok(mut out) = stream.try_clone() else { return };
    let (tx, lines) = sync_channel(1);
    let gone = session.door.gone.clone();
    // Reads on during a call, to notice when the agent leaves or cancels it.
    std::thread::spawn(move || {
        let mut from = BufReader::new(stream);
        loop {
            let mut line = String::new();
            let read = (&mut from).take(LONGEST_LINE).read_line(&mut line);
            if read.is_err() || !line.ends_with('\n') || tx.send(line).is_err() {
                break;
            }
        }
        gone.store(true, Ordering::SeqCst);
    });
    let mut greeted = false;
    for line in lines {
        if !greeted {
            greeted = true;
            let _ = session.door.act(|app| app.say("An agent is using the emulator. Settings has the switch to stop that."));
        }
        let answer = match serde_json::from_str::<Value>(&line) {
            Ok(call) => session.call(call["tool"].as_str().unwrap_or_default(), &call["arguments"]),
            Err(e) => Err(format!("Not JSON: {e}")),
        };
        let answer = match answer {
            Ok(ok) => json!({ "ok": ok }),
            Err(why) => json!({ "error": why }),
        };
        if out.write_all(format!("{answer}\n").as_bytes()).is_err() {
            break;
        }
    }
    // Ends the other thread too.
    let _ = out.shutdown(Shutdown::Both);
}

impl App {
    /// Lets agents in from now on, if the window is there to do their work.
    pub fn open_agents(&mut self) {
        let Some(handle) = self.handle.get().cloned() else { return };
        self.open_agents_with(socket(), move |job| handle.update_if(|app, _| job(app)));
    }

    fn open_agents_with(&mut self, path: Option<PathBuf>, send: impl Fn(Job) + Send + Sync + 'static) {
        self.agents = None;
        match path.ok_or("there is no home folder".into()).and_then(|path| Server::start(path, send)) {
            Ok(server) => self.agents = Some(server),
            Err(why) => {
                let why = format!("Agents can't use this emulator: {why}.");
                // For whoever started it with --agents and doesn't see the window.
                eprintln!("{why}");
                self.say(why);
            }
        }
    }

    /// As if they were let in. Nothing answers.
    pub fn open_agents_for_picture(&mut self) {
        let path = std::env::temp_dir().join(format!("tr8s-picture-{}/socket", std::process::id()));
        self.open_agents_with(Some(path), |_| ());
    }

    pub fn set_agents(&mut self, on: bool) {
        if on {
            self.open_agents();
        } else {
            self.agents = None;
            self.drop_agents();
        }
        self.remember(ALLOWED, on && self.agents.is_some());
    }
}

/// The command that tells an agent's program about the emulator, for a shell.
pub fn setup(program: &str) -> String {
    let app = std::env::current_exe().map_or("tr8s-app".into(), |p| p.to_string_lossy().into_owned());
    let scope = if program == "claude" { " --scope user" } else { "" };
    format!("{program} mcp add{scope} tr8s-emulator -- '{}' --mcp", app.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests;
