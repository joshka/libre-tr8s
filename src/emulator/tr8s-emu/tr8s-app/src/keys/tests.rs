use super::*;
use crate::engine::{Command, Media, Runner};
use crate::tests::local;
use std::path::Path;
use std::sync::Arc;

fn media() -> Option<Media> {
    let image = local("firmware.bin")?;
    let flash = local("boot-flash.bin")?;
    let mut media = Media::firmware(std::fs::read(image).unwrap()).unwrap();
    media.flash = Some(Arc::new(std::fs::read(flash).unwrap()));
    Some(media)
}

/// Runs on, collecting every screen on the way.
fn watch(r: &mut Runner, ms: u64, seen: &mut Vec<String>) {
    let end = r.ms() + ms;
    while r.ms() < end {
        r.run_until(r.ms() + 20);
        let text = r.frame().text();
        if seen.last() != Some(&text) {
            seen.push(text);
        }
    }
}

fn tap(r: &mut Runner, id: u8) {
    r.apply(Command::Button(id, true));
    r.run_until(r.ms() + 60);
    r.apply(Command::Button(id, false));
    r.run_until(r.ms() + 250);
}

fn act(r: &mut Runner, part: Part, avoid: &[u8]) -> Vec<Command> {
    match part {
        Value => r.apply(Command::Encoder(0, 1)),
        Tempo => r.apply(Command::Encoder(1, 1)),
        Knob(_, id) => r.apply(Command::Value(id, 200)),
        AnyKnob => r.apply(Command::Value(LANES[1][1], 200)),
        Menu(..) => r.apply(Command::Usb(true)),
        Button(PAD) => {
            r.apply(Command::Pad(160));
            return vec![Command::Pad(0)];
        }
        _ => {
            let id = part.buttons().into_iter().find(|id| !avoid.contains(id)).unwrap();
            r.apply(Command::Button(id, true));
            return vec![Command::Button(id, false)];
        }
    }
    vec![]
}

/// How the firmware shows that it took a combination for one.
enum Proof {
    /// The screen says this at some point.
    Says(&'static str),
    /// The screen never says this, as it does if the buttons are pressed one after another.
    Never(&'static str),
    /// This button's light ends up other than if they are pressed one after another.
    Light(u8),
    /// This button's light ends up other than if the last one is pressed alone.
    LightAlone(u8),
    /// The trigger pad's light ends up blinking, and doesn't if they are pressed one after another.
    PadBlinks,
    /// So do at least this many lights.
    Lights(usize),
    /// More notes play than one after another.
    Notes,
    /// Another test shows it.
    Elsewhere,
}
use Proof::*;

const PROOFS: &[(&str, Proof)] = &[
    ("pattern settings", Says("PTN SETTING")), ("kit edit", Says("KIT: Level")), ("inst edit", Says("INST:BD Tune")), ("sample edit", Says("SAMPLE:BD Start")),
    ("mixer", Says("MIX:")), ("fill in edit", Says("FILL IN EDIT")), ("erase motion", Says("ERASE MOTION")), ("step loop", Says("STEP LOOP")),
    ("sub step or flam", Says("FLAM")), ("save pattern and kit", Says("Overwrite?")), ("restart or silence", Never("TR-REC:")), ("tap tempo", Elsewhere),
    ("nudge −", Says("NUDGE -")), ("nudge +", Says("NUDGE +")), ("weak beat", Light(10)), ("solo", Lights(8)), ("start of that variation", Never("*")),
    ("big steps", Elsewhere), ("0.1 BPM", Elsewhere), ("master FX edit", Never("14.00step")), ("show its value", Never("200")), ("storage mode", Says("STORAGE MODE")),
    ("bank", Says("SELECT PTN BANK")), ("random pattern", Says("Random Pattern!")), ("chain the patterns between", Never("SOHOuse")), ("play both", Light(VARIATION)),
    ("select both", Light(TRACK)), ("record there", Never("*")), ("master probability", Says("MstrProb")), ("record the inst pad or not", PadBlinks),
    ("divisions", Says("1/3")), ("sub step", LightAlone(10)), ("clear motion", Says("MOTION ERASED")), ("clear the track's motion", Says("INST ERASED")),
    ("clear the variation's motion", Says("MOTION ERASED")), ("clear the knob's motion", Says("CTRL ERASED")), ("record motion while held", Light(MOTION_REC)),
    ("keep the roll on", Light(11)), ("roll that goes on", Notes), ("play a roll", Notes), ("fill in", Lights(8)), ("variation as fill in", Lights(8)),
    ("scatter depth", Elsewhere), ("mute", Lights(20)), ("unmute all", Lights(20)), ("mark tempo", Says("Tempo Marked!")), ("marked tempo", Says("Empty!")),
    ("save pattern", Says("Pattern To:")), ("save kit", Says("Kit      To:")), ("copy pattern", Says("PTN COPY")), ("copy kit", Says("KIT COPY")),
    ("copy inst", Says("INST COPY")), ("copy track", Says("TRACK COPY")), ("copy variation", Says("VARIATION COPY")), ("delete pattern", Says("PATTERN CLEARED")),
    ("clear variation", Says("VARI. CLEARED")), ("factory reset", Elsewhere), ("reload pattern", Says("PTN RELOADED!")), ("reload controllers", Says("KIT KNOB RELOAD!")),
    ("reload the inst's controllers", Says("INT KNOB RELOAD!")), ("reload variation", Says("VARI RELOADED!")), ("reload track", Says("TRACK RELOADED!")),
    ("reload that knob", Never("GENERAL")), ("reload that inst", Says("Reload Inst!")), ("reload every inst", Says("Reload All Inst!")),
    ("random inst", Says("Random Inst!")), ("random kit", Says("Random All Inst!")), ("search tones", Says("INST SEARCH")), ("reverb time", Says("REVERB Time")),
    ("delay into reverb", Says("DELAY Reverb Send")), ("change the value, or steps of 10", Elsewhere), ("what its CTRL does", Says("KIT CTRL:BD")),
    ("choose what CTRL does", Says("KIT CTRL:SD")), ("choose what MASTER FX does", Says("FX CTRL")), ("alternate sound, or keep a step loop on", Says("ALT")),
    ("clear track", Says("TRACK CLEARED")), ("reverb send", Says("INST:BD Reverb Send")), ("delay send", Says("INST:BD Delay Send")), ("inst FX", Says("INST:BD     CMPD")),
    ("trigger out steps", Lights(8)), ("group them", Says("GROUP")), ("step velocity", Says("STEP 1")), ("step motion", Says("STEP 1")),
    ("previous step value", Never("<COPY>")), ("next step value", Says("DLY LEVEL")), ("clear step value", Says("  * ")), ("step value, or roll", Says("OFF")), ("roll", Light(SUB)),
];

struct Outcome {
    seen: Vec<String>,
    pad_blinks: bool,
    /// The lights while everything is held, and once it's let go.
    lights: [Vec<u8>; 2],
    notes: u64,
}

fn shifted(r: &mut Runner, id: u8) {
    r.apply(Command::Button(SHIFT, true));
    r.run_until(r.ms() + 60);
    tap(r, id);
    r.apply(Command::Button(SHIFT, false));
    r.run_until(r.ms() + 150);
}

#[derive(Clone, Copy, PartialEq)]
enum Way {
    Together,
    Apart,
    /// Only the last one.
    Alone,
}

/// Gets to where a combination works, does it, and tells what came of it.
fn perform(media: &Media, c: &Combo, way: Way) -> Outcome {
    let mut r = Runner::new(media);
    r.run_until(4300);
    match c.when {
        w if w.contains("INST GROUP") => shifted(&mut r, KIT),
        w if w.starts_with("while playing") => [TR_REC, START].map(|id| tap(&mut r, id)).into_iter().collect(),
        w if w.contains("while MUTE") => [TR_REC, MUTE].map(|id| tap(&mut r, id)).into_iter().collect(),
        w if w.starts_with("PTN SELECT") => tap(&mut r, PTN_SELECT),
        w if w.starts_with("LAST") => tap(&mut r, LAST),
        w if w.starts_with("INST screen") => tap(&mut r, INST),
        w if w.starts_with("INST PLAY") => tap(&mut r, INST_PLAY),
        w if w.starts_with("step loop") => {
            tap(&mut r, START);
            shifted(&mut r, INST_PLAY);
        }
        // Steps go to an instrument, and none is selected at first.
        w if w.contains("instrument selected") => [TRACK, TR_REC].map(|id| tap(&mut r, id)).into_iter().collect(),
        _ => tap(&mut r, TR_REC),
    }
    r.run_until(r.ms() + 300);
    let (mut seen, before) = (vec![], r.details().notes);
    let mut held = vec![];
    for part in c.hold.iter().filter(|_| way != Way::Alone) {
        let id = part.buttons()[0];
        held.push(id);
        r.apply(Command::Button(id, true));
        watch(&mut r, if c.when.contains("long press") { 1500 } else { 150 }, &mut seen);
        if way == Way::Apart {
            r.apply(Command::Button(id, false));
            watch(&mut r, 150, &mut seen);
        }
    }
    // Those two show on a step that isn't lit yet, as 11 isn't in this track.
    let then = if matches!(c.brief, "weak beat" | "sub step") { Pads(11, 11) } else { c.then };
    let ups = act(&mut r, then, &held);
    // A roll takes as long as the pad is down.
    watch(&mut r, if c.brief.contains("roll") { 500 } else { 100 }, &mut seen);
    ups.into_iter().for_each(|up| r.apply(up));
    watch(&mut r, 700, &mut seen);
    let lights = r.frame().leds.to_vec();
    if way == Way::Together {
        held.iter().for_each(|&id| r.apply(Command::Button(id, false)));
    }
    watch(&mut r, 300, &mut seen);
    let (after, notes) = (r.frame().leds.to_vec(), r.details().notes - before);
    let mut pad = vec![];
    if matches!(c.then, Button(PAD)) {
        let end = r.ms() + 1000;
        while r.ms() < end {
            r.run_until(r.ms() + 40);
            pad.push(r.frame().leds[PAD_LED as usize]);
        }
    }
    Outcome { seen, pad_blinks: pad.contains(&0) && pad.iter().any(|&v| v > 0), lights: [lights, after], notes }
}

fn changed(a: &[u8], b: &[u8]) -> bool {
    a.iter().zip(b).any(|(x, y)| x.abs_diff(*y) > 12)
}

fn prove(media: &Media, c: &Combo, proof: &Proof) -> Result<(), String> {
    let leds = |id: u8| match button_led(id) {
        _ if id == PAD => vec![PAD_LED],
        Some(Led::One(a)) => vec![a],
        Some(Led::RedGreen(a, b)) => vec![a, b],
        Some(Led::Rgb(a, b, c)) => vec![a, b, c],
        None => vec![],
    };
    let one = perform(media, c, Way::Together);
    let good = match proof {
        Elsewhere => true,
        Says(text) => one.seen.iter().any(|s| s.contains(text)),
        _ => {
            let two = perform(media, c, if matches!(proof, LightAlone(_)) { Way::Alone } else { Way::Apart });
            let of = |o: &Outcome, n: usize, id| leds(id).iter().map(|&l| o.lights[n][l as usize]).collect::<Vec<_>>();
            match proof {
                Never(text) => two.seen.iter().any(|s| s.contains(text)) && !one.seen.iter().any(|s| s.contains(text)),
                Light(id) | LightAlone(id) => (0..2).any(|n| changed(&of(&one, n, *id), &of(&two, n, *id))),
                PadBlinks => one.pad_blinks && !two.pad_blinks,
                Lights(many) => one.lights[0].iter().zip(&two.lights[0]).filter(|(x, y)| x.abs_diff(**y) > 60).count() >= *many,
                _ => one.notes > two.notes,
            }
        }
    };
    if good { Ok(()) } else { Err(format!("{}: {:?}, {} notes", c.brief, one.seen, one.notes)) }
}

/// Every combination of the manual, on Roland's v3.00.
#[test]
fn the_firmware_takes_each_combination_for_one() {
    for c in COMBOS {
        assert_eq!(PROOFS.iter().filter(|p| p.0 == c.brief).count(), 1 , "{}", c.brief);
    }
    let Some(media) = media() else { return };
    let next = std::sync::atomic::AtomicUsize::new(0);
    let failed = std::sync::Mutex::new(vec![]);
    std::thread::scope(|s| {
        for _ in 0..6 {
            s.spawn(|| {
                while let Some(c) = COMBOS.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    let proof = &PROOFS.iter().find(|p| p.0 == c.brief).unwrap().1;
                    if !matches!(proof, Elsewhere)
                        && let Err(e) = prove(&media, c, proof)
                    {
                        failed.lock().unwrap().push(e);
                    }
                }
            });
        }
    });
    let failed = failed.into_inner().unwrap();
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

#[test]
fn clear_held_as_the_power_comes_on_offers_the_factory_reset() {
    let Some(media) = media() else { return };
    let mut r = Runner::new(&media);
    r.apply(Command::Button(CLEAR, true));
    let mut seen = vec![];
    watch(&mut r, 5000, &mut seen);
    println!("{seen:?}");
    assert!(seen.iter().any(|s| s.to_uppercase().contains("FACTORY")), "{seen:?}");
}

#[test]
fn manual_trig_with_value_sets_the_scatter_depth() {
    let Some(media) = media() else { return };
    let mut r = Runner::new(&media);
    r.run_until(4300);
    r.apply(Command::Button(AUTO_FILL, true));
    r.run_until(r.ms() + 150);
    tap(&mut r, 15);
    r.apply(Command::Button(AUTO_FILL, false));
    r.apply(Command::Button(MANUAL_TRIG, true));
    r.run_until(r.ms() + 200);
    let mut seen = vec![];
    r.apply(Command::Encoder(0, 1));
    watch(&mut r, 300, &mut seen);
    assert!(seen.iter().any(|s| s.contains("ScatterDepth   5")), "{seen:?}");
}

#[test]
fn value_and_tempo_move_otherwise_with_a_button_held() {
    let Some(media) = media() else { return };
    let mut r = Runner::new(&media);
    r.run_until(4300);
    let turned = |r: &mut Runner, hold: Option<u8>, which: usize| {
        hold.iter().for_each(|&id| r.apply(Command::Button(id, true)));
        r.run_until(r.ms() + 100);
        r.apply(Command::Encoder(which, 1));
        r.run_until(r.ms() + 200);
        let now = (r.frame().text(), r.frame().digits);
        r.apply(Command::Encoder(which, -1));
        r.run_until(r.ms() + 200);
        hold.iter().for_each(|&id| r.apply(Command::Button(id, false)));
        r.run_until(r.ms() + 200);
        now
    };
    let start = r.frame().digits;
    let (whole, tenth) = (turned(&mut r, None, 1).1, turned(&mut r, Some(SHIFT), 1).1);
    assert!(whole != start && tenth != start && whole != tenth, "{start:?} {whole:?} {tenth:?}");
    // Three taps 400 ms apart are 150 BPM.
    r.apply(Command::Button(SHIFT, true));
    r.run_until(r.ms() + 80);
    for _ in 0..4 {
        r.apply(Command::Button(ENTER, true));
        r.run_until(r.ms() + 60);
        r.apply(Command::Button(ENTER, false));
        r.run_until(r.ms() + 340);
    }
    r.apply(Command::Button(SHIFT, false));
    // Lit segments of 1, 5, 0 and 0, whose point may be lit too.
    let digits = r.frame().digits.map(|d| d & 0x7f);
    assert_eq!(digits[..3], [6, 109, 63], "{digits:?}");
    r.run_until(r.ms() + 200);
    tap(&mut r, INST);
    let [one, ten, kind] = [None, Some(ENTER), Some(SHIFT)].map(|hold| turned(&mut r, hold, 0).0);
    assert!(one.contains("BD") && ten.contains("BD") && one != ten, "{one} / {ten}");
    assert!(!kind.contains("  BD"), "{kind}");
}

// ---- The Mac's side ----------------------------------------------------------------------------

use crate::hands::By;
use crate::{App, Drive, Run, panel};
use rune::{Env, Mods, PhysicalInput, Runtime, WheelEvent};
use std::cell::RefCell;
use std::rc::Rc;

type Log = Rc<RefCell<Vec<Told>>>;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Told {
    Down(u8),
    Up(u8),
    Knob(u8),
    Dial(usize),
    Usb,
}

/// A machine that only writes down what it is told.
struct Spy(Log);

impl Drive for Spy {
    fn send(&self, command: Command) {
        self.0.borrow_mut().push(match command {
            Command::Button(id, true) => Told::Down(id),
            Command::Button(id, false) => Told::Up(id),
            Command::Pad(0) => Told::Up(PAD),
            Command::Pad(_) => Told::Down(PAD),
            Command::Value(id, _) => Told::Knob(id),
            Command::Encoder(which, _) => Told::Dial(which),
            Command::Usb(_) => Told::Usb,
            _ => return,
        });
    }
    fn frame(&self) -> crate::engine::Frame {
        Default::default()
    }
    fn details(&self) -> crate::engine::Details {
        Default::default()
    }
    fn take(&self) -> Option<crate::engine::Take> {
        None
    }
    fn silent(&self) -> Option<String> {
        None
    }
    fn news(&self) -> Option<String> {
        None
    }
}

/// The app as it really is, but for a window and a machine.
struct Desk {
    rt: Runtime<App>,
    log: Log,
    mods: Mods,
}

impl Desk {
    fn new() -> Desk {
        let log = Log::default();
        let media = Media {
            image: Default::default(),
            flash: None,
            nor: None,
            memory: None,
            stand_ins: false,
            known: true,
            usbdiag: false,
        };
        let mut app = App::new();
        app.labels = true;
        app.run = Some(Run { engine: Box::new(Spy(log.clone())), media, name: "spy".into(), still: true });
        // The smallest there is, where controls are most likely to be in each other's way.
        let size = (panel::MIN.0, panel::MIN.1 + panel::HINT + crate::TOOLBAR + 1.0);
        let mut rt = crate::window(app, size.1).headless_runtime(size, Env::new(true, 1.0));
        rt.window_focus(true);
        rt.set_wheel_glide(false);
        rt.frame(0.0);
        Desk { rt, log, mods: Mods::default() }
    }

    fn told(&mut self) -> Vec<Told> {
        std::mem::take(&mut self.log.borrow_mut())
    }

    fn mods(&mut self, mods: Mods) {
        self.mods = mods;
        self.rt.physical_input(PhysicalInput::Modifiers(mods));
        self.rt.frame(0.0);
    }

    /// Moves a key as macOS tells it: with what it types right now, and what it would type alone.
    fn key(&mut self, key: HostKey, down: bool) {
        let mods = self.mods;
        let (key, base, code) = match key {
            HostKey::Return => (Key::Enter, None, "Enter"),
            HostKey::Delete => (Key::Backspace, None, "Backspace"),
            HostKey::Char(c) => (Key::Text(if mods.alt { "¡".into() } else if mods.shift && c == '1' { "!".into() } else if mods.shift { c.to_uppercase().to_string() } else { c.into() }), Some(c), "a"),
        };
        let physical = code.parse::<rune::Shortcut>().unwrap().physical_key();
        let input = PhysicalInput::Key { key: physical, mods, pressed: down, repeat: false, text: None, consumed_mods: Default::default() };
        self.rt.physical_key_input(input, KeyEvent { key, mods }, base);
        self.rt.frame(0.0);
    }

    fn arrow(&mut self, key: Key) {
        self.rt.key(KeyEvent { key, mods: self.mods });
        self.rt.frame(0.0);
        self.rt.frame(0.0);
    }

    /// Presses or lets go of the key of a button, with the modifiers it takes.
    fn button(&mut self, id: u8, down: bool) {
        if id == SHIFT {
            return self.mods(Mods { shift: down, ..self.mods });
        }
        let (key, alt) = stroke(id).unwrap_or_else(|| panic!("no key for {}", button_name(id)));
        let before = self.mods;
        self.mods(Mods { alt, ..before });
        self.key(key, down);
        self.mods(before);
    }

    /// Goes to a knob by ⌥ and the arrows alone.
    fn go_to(&mut self, want: &str) {
        let ways = [Key::Left, Key::Right, Key::Up, Key::Down];
        let mut paths = vec![(None::<String>, vec![])];
        let mut n = 0;
        while paths[n].0.as_deref() != Some(want) {
            for way in &ways {
                if let Some(to) = panel::beside(paths[n].0.as_deref(), way)
                    && !paths.iter().any(|p| p.0.as_ref() == Some(&to))
                {
                    let path = paths[n].1.iter().chain([way]).cloned().collect::<Vec<_>>();
                    paths.push((Some(to), path));
                }
            }
            n += 1;
            assert!(n < paths.len(), "no way to {want}");
        }
        let before = self.mods;
        self.mods(Mods { alt: true, ..before });
        for way in paths.swap_remove(n).1 {
            self.arrow(way);
        }
        self.mods(before);
        assert_eq!(self.focused().as_deref(), Some(want));
    }

    fn focused(&self) -> Option<String> {
        self.rt.elements().into_iter().find(|e| e.focused).and_then(|e| e.key.map(|k| k.to_string()))
    }

    fn at(&self, key: &str) -> (f32, f32) {
        self.rt.find(key).unwrap_or_else(|| panic!("{key} isn't on the panel"))
    }

    fn click(&mut self, key: &str) {
        let (x, y) = self.at(key);
        self.rt.pointer_down(x, y);
        self.rt.frame(0.0);
        self.rt.pointer_up(x, y);
        self.rt.frame(0.0);
    }

    fn wheel(&mut self, x: f32, y: f32, by: f32) {
        // Sideways if ⇧ is down, as macOS has it.
        let event = if self.mods.shift { WheelEvent::new(by, 0.0) } else { WheelEvent::new(0.0, by) };
        self.rt.wheel_event(event.at(x, y));
        self.rt.frame(0.0);
    }

    fn right_click(&mut self, key: &str) {
        let (x, y) = self.at(key);
        self.rt.secondary_down(x, y);
        self.rt.secondary_up(x, y);
        self.rt.frame(0.0);
    }
}

fn stroke(id: u8) -> Option<(HostKey, bool)> {
    let chars = STEP_KEYS.chars().chain(TRACK_KEYS.chars()).chain(OTHERS.iter().map(|o| o.0)).map(HostKey::Char);
    let keys: Vec<_> = chars.chain([HostKey::Return, HostKey::Delete]).collect();
    [false, true].into_iter().flat_map(|alt| keys.iter().map(move |&k| (k, alt))).find(|&(k, alt)| control(k, alt) == Some(id))
}

fn every_button() -> impl Iterator<Item = u8> {
    BUTTONS.iter().map(|b| b.1).chain([SHIFT, CLEAR, PAD])
}

fn element(id: u8) -> String {
    if id == PAD { "pad".into() } else { format!("button-{id:02x}") }
}

#[test]
fn every_button_has_a_key_of_its_own_a_label_and_a_place() {
    let mut desk = Desk::new();
    let mut labels = std::collections::BTreeSet::new();
    for id in every_button() {
        assert!(labels.insert(label(id).unwrap_or_else(|| panic!("{} has no label", button_name(id)))), "two of {:?}", label(id));
        assert!(panel::button_places().iter().any(|p| p.0 == id), "{} has no place for its label", button_name(id));
        desk.button(id, true);
        desk.button(id, false);
        assert_eq!(desk.told(), [Told::Down(id), Told::Up(id)], "{} by key", button_name(id));
        desk.click(&element(id));
        assert_eq!(desk.told(), [Told::Down(id), Told::Up(id)], "{} by mouse", button_name(id));
    }
    // What the label says is the key.
    for id in every_button().filter(|&id| id != SHIFT) {
        let (key, alt) = stroke(id).unwrap();
        let typed = match key {
            HostKey::Char(' ') => "space".into(),
            HostKey::Char(c) => c.to_ascii_uppercase().to_string(),
            HostKey::Return => "↩".into(),
            HostKey::Delete => "⌫".into(),
        };
        assert_eq!(label(id).unwrap(), format!("{}{typed}", if alt { "⌥" } else { "" }));
    }
}

#[test]
fn every_knob_and_fader_turns_by_key_and_wheel() {
    let mut desk = Desk::new();
    let all = panel::turning();
    // The faders and three knobs of each track, nine others, the fill in switch and two dials.
    assert_eq!(all.len(), 11 * 4 + 9 + 1 + 2);
    for (key, _) in all {
        // So that the wheel isn't still turning the one before.
        desk.rt.frame(1.0);
        desk.told();
        desk.go_to(&key);
        desk.arrow(Key::Up);
        let by_key = desk.told();
        assert!(matches!(by_key[..], [Told::Knob(_) | Told::Dial(_)]), "{key}: {by_key:?}");
        let (x, y) = desk.at(&key);
        desk.wheel(x, y, -40.0);
        assert_eq!(desk.told()[..1], by_key, "{key} by wheel");
        desk.arrow(Key::Escape);
        assert_eq!(desk.focused(), None);
    }
}

/// The parts of a combination, one button each.
fn pick(c: &Combo) -> (Vec<u8>, Option<u8>) {
    let held: Vec<u8> = c.hold.iter().map(|p| p.buttons()[0]).collect();
    let then = c.then.buttons().into_iter().find(|id| !held.contains(id));
    (held, then)
}

fn expected(held: &[u8], c: &Combo, then: Option<u8>) -> Vec<Told> {
    let mut want: Vec<Told> = held.iter().map(|&id| Told::Down(id)).collect();
    want.extend(match (c.then, then) {
        (_, Some(id)) => vec![Told::Down(id), Told::Up(id)],
        (Value, _) => vec![Told::Dial(0)],
        (Tempo, _) => vec![Told::Dial(1)],
        (Knob(_, id), _) => vec![Told::Knob(id)],
        (AnyKnob, _) => vec![Told::Knob(LANES[1][1])],
        _ => vec![Told::Usb],
    });
    want
}

fn knob_key(part: Part) -> Option<String> {
    match part {
        Value => Some("dial-0".into()),
        Tempo => Some("dial-1".into()),
        Knob(_, id) => Some(format!("knob-{id:02x}")),
        AnyKnob => Some(format!("knob-{:02x}", LANES[1][1])),
        _ => None,
    }
}

/// Another test covers restarting.
fn restarts(c: &Combo) -> bool {
    matches!(c.then, Menu(name, _) if name.contains("Restart"))
}

#[test]
fn every_combination_works_with_the_keyboard_alone() {
    for c in COMBOS.iter().filter(|c| !restarts(c)) {
        let mut desk = Desk::new();
        let (held, then) = pick(c);
        if matches!(c.then, Knob(..) | AnyKnob) {
            desk.go_to(&knob_key(c.then).unwrap());
        }
        let menu = matches!(c.then, Menu(..));
        for &id in &held {
            if menu {
                // ⌘L first, as its ⌘ would let go of what a key holds.
                desk.rt.state.hold_next();
            }
            desk.button(id, true);
        }
        match (c.then, then) {
            (_, Some(id)) => [true, false].into_iter().for_each(|down| desk.button(id, down)),
            (Tempo, _) => desk.arrow(Key::Right),
            (Menu(..), _) => {
                held.iter().for_each(|&id| desk.button(id, false));
                desk.mods(Mods { cmd: true, ..Mods::default() });
                desk.rt.state.toggle_usb();
                desk.mods(Mods::default());
            }
            _ => desk.arrow(Key::Up),
        }
        assert_eq!(desk.told(), expected(&held, c, then), "{}", c.brief);
        if menu { desk.arrow(Key::Escape) } else { held.iter().for_each(|&id| desk.button(id, false)) }
        assert_eq!(desk.told(), held.iter().map(|&id| Told::Up(id)).collect::<Vec<_>>(), "{} let go", c.brief);
    }
}

#[test]
fn every_combination_works_with_the_mouse_alone() {
    for c in COMBOS.iter().filter(|c| !restarts(c)) {
        let mut desk = Desk::new();
        let (held, then) = pick(c);
        held.iter().for_each(|&id| desk.right_click(&element(id)));
        if let Some(id) = then {
            desk.click(&element(id));
        } else if let Some(key) = knob_key(c.then) {
            let (x, y) = desk.at(&key);
            desk.wheel(x, y, -10.0);
        } else {
            desk.rt.state.toggle_usb();
        }
        assert_eq!(desk.told(), expected(&held, c, then), "{}", c.brief);
        desk.click("let-go");
        assert_eq!(desk.told(), held.iter().map(|&id| Told::Up(id)).collect::<Vec<_>>(), "{} let go", c.brief);
    }
}

#[test]
fn keys_hold_buttons_while_the_mouse_does_the_rest() {
    let mut desk = Desk::new();
    desk.button(SHIFT, true);
    let (x, y) = desk.at("dial-0");
    desk.wheel(x, y, -10.0);
    desk.click(&element(KIT));
    desk.button(SHIFT, false);
    assert_eq!(desk.told(), [Told::Down(SHIFT), Told::Dial(0), Told::Down(KIT), Told::Up(KIT), Told::Up(SHIFT)]);
}

#[test]
fn nothing_sticks() {
    let mut desk = Desk::new();
    let alt = Mods { alt: true, ..Mods::default() };
    // ⌥ goes up before the 1 that it made a variation.
    desk.mods(alt);
    desk.key(HostKey::Char('1'), true);
    desk.mods(Mods::default());
    desk.key(HostKey::Char('1'), false);
    assert_eq!(desk.told(), [Told::Down(VARIATION), Told::Up(VARIATION)]);
    // ⌘ goes down in the middle, and the key's release may never come.
    desk.button(SHIFT, true);
    desk.key(HostKey::Char('z'), true);
    desk.mods(Mods { cmd: true, shift: true, ..Mods::default() });
    assert_eq!(desk.told(), [Told::Down(SHIFT), Told::Down(PTN_SELECT), Told::Up(SHIFT), Told::Up(PTN_SELECT)]);
    desk.mods(Mods::default());
    // So does another window, but a latch is there on purpose.
    desk.right_click(&element(MUTE));
    desk.key(HostKey::Char('z'), true);
    desk.told();
    desk.rt.window_focus(false);
    desk.rt.frame(0.0);
    desk.rt.frame(0.0);
    assert_eq!(desk.told(), [Told::Up(PTN_SELECT)]);
    assert!(desk.rt.state.held(MUTE));
    desk.key(HostKey::Char('z'), false);
    assert_eq!(desk.told(), []);
}

#[test]
fn a_latched_button_lets_go_by_click_key_or_escape() {
    let mut desk = Desk::new();
    let key = element(COPY);
    for way in 0..4 {
        desk.right_click(&key);
        assert_eq!(desk.told(), [Told::Down(COPY)]);
        match way {
            0 => desk.right_click(&key),
            1 => desk.click(&key),
            2 => [true, false].into_iter().for_each(|down| desk.button(COPY, down)),
            _ => desk.arrow(Key::Escape),
        }
        assert_eq!(desk.told(), [Told::Up(COPY)], "{way}");
    }
    // The toolbar's button makes the next click stay.
    desk.click("Hold");
    desk.click(&key);
    assert_eq!(desk.told(), [Told::Down(COPY)]);
    // A shortcut with ⇧ in it leaves a latched SHIFT alone.
    desk.right_click(&element(SHIFT));
    desk.mods(Mods { shift: true, ..Mods::default() });
    desk.mods(Mods::default());
    assert_eq!(desk.told(), [Told::Down(SHIFT)]);
}

#[test]
fn a_latched_button_is_down_as_the_power_comes_on() {
    let Some(media) = media() else { return };
    let mut app = App::new();
    app.sound = false;
    app.latch(CLEAR);
    app.grab(By::Pointer, MUTE);
    app.flash = media.flash.clone();
    app.start(media, "v3.00".into());
    assert_eq!(app.hands.down(), [CLEAR]);
    let start = std::time::Instant::now();
    while !app.run.as_ref().unwrap().engine.frame().text().contains("FACTORY RESET") {
        assert!(start.elapsed().as_secs() < 20, "{}", app.run.as_ref().unwrap().engine.frame().text());
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[test]
fn the_labels_stay_off_once_turned_off() {
    let dir = std::env::temp_dir().join(format!("tr8s-app-labels-{}", std::process::id()));
    let mut app = App::new();
    app.folder = Some(dir.clone());
    let off = |app: &App| app.remembers(crate::LABELS_OFF);
    app.labels = true;
    app.toggle_labels();
    assert!(off(&app) && app.message.is_none());
    app.toggle_labels();
    assert!(!off(&app) && app.message.is_none());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The audit in the documentation is this table. `TR8S_WRITE_DOCS=1 cargo test documentation` writes it.
#[test]
fn the_documentation_lists_every_combination() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs/key-combinations.md");
    let now = std::fs::read_to_string(&path).unwrap();
    let mark = "<!-- Made from COMBOS in tr8s-app/src/keys.rs -->\n";
    let mut table = String::from("\n| Together | Does | When | Page | Keyboard | Mouse |\n| --- | --- | --- | --- | --- | --- |\n");
    for c in COMBOS {
        let names = |sep: &str| c.hold.iter().map(|p| p.name()).collect::<Vec<_>>().join(sep);
        let keys = c.hold.iter().map(|p| p.key()).collect::<Vec<_>>().join(" and ");
        let keyboard = match c.then {
            Menu(_, key) => format!("⌘L, {keys}, then {key}"),
            Knob(..) | AnyKnob => format!("{}, holding {keys}", c.then.key()),
            _ => format!("hold {keys}, press {}", c.then.key()),
        };
        let mouse = match c.then {
            Value | Tempo | Knob(..) | AnyKnob => format!("turn {}", c.then.name()),
            Menu(name, _) => format!("choose {name}"),
            _ => format!("click {}", c.then.name()),
        };
        table += &format!("| {} + {} | {} | {} | {} | {} | right-click {}, {mouse} |\n", names(" + "), c.then.name(), c.brief, c.when, c.page, keyboard.replace('`', "\\`"), names(" and "));
    }
    let head = now.split(mark).next().unwrap();
    let want = format!("{head}{mark}{table}");
    if std::env::var_os("TR8S_WRITE_DOCS").is_some() {
        std::fs::write(&path, want).unwrap();
    } else {
        assert!(now == want, "docs/key-combinations.md is out of date");
    }
}

#[test]
fn the_help_menu_leads_to_guides_that_exist() {
    let menus = crate::menus(crate::Menu::default());
    let ids: Vec<_> = menus.iter().map(|m| m.item_id().to_owned()).collect();
    for id in ["help-keys", "help-combinations", "help-guide", "help-music-programs", "help-manual", "help-report"] {
        assert_eq!(ids.iter().filter(|i| *i == id).count(), 1, "{id}");
    }
    for path in [crate::COMBINATIONS, crate::GUIDE, crate::MUSIC_PROGRAMS] {
        assert!(crate::guide(path).is_ok(), "{path}");
    }
}
