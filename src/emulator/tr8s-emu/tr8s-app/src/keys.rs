//! Which key of the Mac's keyboard is which control, and every combination the manual asks for.
use crate::hands::PAD;
use rune::{Key, KeyEvent};
use tr8s_emu::front::*;

/// A key by what it types with nothing else held, so that its release is known for what it is even if
/// ⌥ or ⇧ came or went in between.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostKey {
    Char(char),
    Return,
    Delete,
}

const STEP_KEYS: &str = "12345678qwertyui";
const TRACK_KEYS: &str = "asdfghjkl;'";
/// The rest, laid out like the panel: the bottom row is what stands left of the tracks, and the keys
/// right of the steps are what stands right of them.
const OTHERS: [(char, u8); 21] = [
    ('z', PTN_SELECT), ('x', TR_REC), ('c', LAST), ('v', SUB), ('b', MOTION_ON), ('n', MOTION_REC), ('m', INST_PLAY), (',', INST_REC),
    ('.', MUTE), ('/', MANUAL_TRIG),
    ('9', KIT), ('0', INST), ('-', SAMPLE), ('=', WRITE),
    ('o', CTRL_SELECT), ('p', COPY), ('[', UTILITY),
    (']', MASTER_FX), ('\\', AUTO_FILL), ('`', ACCENT), (' ', START),
];

pub fn id_of(event: &KeyEvent, base: Option<char>) -> Option<HostKey> {
    Some(match &event.key {
        Key::Text(s) => HostKey::Char(base.or_else(|| s.chars().next())?.to_ascii_lowercase()),
        Key::Enter => HostKey::Return,
        Key::Backspace => HostKey::Delete,
        _ => return None,
    })
}

/// The control a key presses. ⌥ makes the number keys the variations.
pub fn control(key: HostKey, alt: bool) -> Option<u8> {
    let at = |keys: &str, c| keys.find(c).map(|n| n as u8);
    match (key, alt) {
        (HostKey::Return, false) => Some(ENTER),
        (HostKey::Return, true) => Some(PAD),
        (HostKey::Delete, _) => Some(CLEAR),
        (HostKey::Char(c), true) => at("12345678", c).map(|n| VARIATION + n),
        (HostKey::Char(c), false) => at(STEP_KEYS, c)
            .map(|n| STEP + n)
            .or_else(|| at(TRACK_KEYS, c).map(|n| TRACK + n))
            .or_else(|| OTHERS.iter().find(|o| o.0 == c).map(|o| o.1)),
    }
}

/// What to call the key of a button, as short as a label must be.
pub fn label(id: u8) -> Option<String> {
    let nth = |keys: &str, n: u8| keys.chars().nth(n.into()).map(|c| c.to_ascii_uppercase().to_string());
    match id {
        SHIFT => Some("⇧".into()),
        CLEAR => Some("⌫".into()),
        ENTER => Some("↩".into()),
        PAD => Some("⌥↩".into()),
        START => Some("space".into()),
        0..=0x0f => nth(STEP_KEYS, id),
        0x10..=0x17 => Some(format!("⌥{}", id - VARIATION + 1)),
        0x18..=0x22 => nth(TRACK_KEYS, id - TRACK),
        _ => OTHERS.iter().find(|o| o.1 == id).map(|o| o.0.to_ascii_uppercase().to_string()),
    }
}

// ---- Combinations ----------------------------------------------------------------------------

/// Something a combination uses.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Button(u8),
    /// Pads from one to another, counted from 1.
    Pads(u8, u8),
    Variations,
    Tracks,
    Value,
    Tempo,
    Knob(&'static str, u8),
    /// Any knob or fader.
    AnyKnob,
    /// An entry of the Device menu.
    Menu(&'static str, &'static str),
}
use Part::*;

impl Part {
    /// The buttons it may stand for.
    pub fn buttons(self) -> Vec<u8> {
        match self {
            Button(id) => vec![id],
            Pads(from, to) => (from - 1..to).collect(),
            Variations => (VARIATION..VARIATION + 8).collect(),
            Tracks => (TRACK..TRACK + 11).collect(),
            _ => vec![],
        }
    }

    #[cfg(test)]
    pub fn name(self) -> String {
        match self {
            Button(MOTION_ON) => "MOTION ON".into(),
            Button(START) => "START/STOP".into(),
            Button(AUTO_FILL) => "AUTO FILL IN ON".into(),
            Button(PAD) => "trigger pad".into(),
            Button(id) => button_name(id),
            Pads(from, to) => format!("pads {from}–{to}"),
            Variations => "A–H".into(),
            Tracks => "BD–RC".into(),
            Value => "VALUE".into(),
            Tempo => "TEMPO".into(),
            Knob(name, _) => name.into(),
            AnyKnob => "any knob or fader".into(),
            Menu(name, _) => name.into(),
        }
    }

    pub fn key(self) -> String {
        match self {
            Button(id) => label(id).unwrap_or_default(),
            Pads(1, 16) => "1–8 Q–I".into(),
            Pads(1, 8) => "1–8".into(),
            Pads(from, to) if from > 8 => format!("{}–{}", label(from - 1).unwrap(), label(to - 1).unwrap()),
            Pads(_, to) => format!("1–8 Q–{}", label(to - 1).unwrap()),
            Variations => "⌥1–8".into(),
            Tracks => "A–'".into(),
            Value => "↑↓".into(),
            Tempo => "←→".into(),
            Knob(..) | AnyKnob => "⌥ arrows to the knob, then ↑↓".into(),
            Menu(_, key) => key.into(),
        }
    }
}

pub struct Combo {
    pub hold: &'static [Part],
    pub then: Part,
    /// A few words for the hint while the button is held.
    pub brief: &'static str,
    /// When it works, or nothing if always.
    pub when: &'static str,
    /// Pages of the reference manual for v3.00 (eng05).
    #[cfg(test)]
    pub page: &'static str,
}

const fn combo(hold: &'static [Part], then: Part, brief: &'static str, when: &'static str, _page: &'static str) -> Combo {
    Combo {
        hold,
        then,
        brief,
        when,
        #[cfg(test)]
        page: _page,
    }
}

const REVERB: Part = Knob("REVERB LEVEL", K_REVERB);
const DELAY: Part = Knob("DELAY LEVEL", K_DELAY_LEVEL);
const FX: Part = Knob("MASTER FX CTRL", K_MASTER_FX);
const ACCENT_LEVEL: Part = Knob("ACCENT LEVEL", K_ACCENT);

/// Everything to be pressed, held or turned together, in the order of the buttons to hold.
pub const COMBOS: &[Combo] = &[
    combo(&[Button(SHIFT)], Button(PTN_SELECT), "pattern settings", "", "17, 54"),
    combo(&[Button(SHIFT)], Button(KIT), "kit edit", "", "24, 54"),
    combo(&[Button(SHIFT)], Button(INST), "inst edit", "", "32, 54"),
    combo(&[Button(SHIFT)], Button(SAMPLE), "sample edit", "", "42, 54"),
    combo(&[Button(SHIFT)], Button(CTRL_SELECT), "mixer", "", "15, 54"),
    combo(&[Button(SHIFT)], Button(AUTO_FILL), "fill in edit", "", "11, 19, 54"),
    combo(&[Button(SHIFT)], Button(MOTION_ON), "erase motion", "", "16, 54"),
    combo(&[Button(SHIFT)], Button(INST_PLAY), "step loop", "", "23, 54"),
    combo(&[Button(SHIFT)], Button(SUB), "sub step or flam", "", "19, 21, 22, 54"),
    combo(&[Button(SHIFT)], Button(WRITE), "save pattern and kit", "", "8, 18, 31, 55"),
    combo(&[Button(SHIFT)], Button(START), "restart or silence", "while playing, or stopped", "4, 11, 15, 54"),
    combo(&[Button(SHIFT)], Button(ENTER), "tap tempo", "tap three times or more; some lists: go on, or name the file", "14, 38, 43, 55"),
    combo(&[Button(SHIFT)], Button(COPY), "nudge −", "in names: erase a letter", "15, 17, 54"),
    combo(&[Button(SHIFT)], Button(UTILITY), "nudge +", "in names: insert a letter", "15, 17, 54"),
    combo(&[Button(SHIFT)], Pads(1, 16), "weak beat", "TR-REC, an instrument selected; pads 1–11 play one in INST PLAY", "19, 21, 22, 54"),
    combo(&[Button(SHIFT)], Tracks, "solo", "while MUTE is lit", "13"),
    combo(&[Button(SHIFT)], Variations, "start of that variation", "while playing", "15, 54"),
    combo(&[Button(SHIFT)], Value, "big steps", "also inst categories, and letter case in names", "4, 17, 32, 54"),
    combo(&[Button(SHIFT)], Tempo, "0.1 BPM", "", "14, 55"),
    combo(&[Button(SHIFT)], FX, "master FX edit", "", "54"),
    combo(&[Button(SHIFT)], AnyKnob, "show its value", "", "15, 54"),
    combo(&[Button(SHIFT)], Menu("Device > Connect USB", "⌘U"), "storage mode", "pattern stopped, USB not connected yet", "52, 55"),
    combo(&[Button(PTN_SELECT)], Pads(1, 8), "bank", "", "6, 11"),
    combo(&[Button(PTN_SELECT)], Button(SAMPLE), "random pattern", "", "12, 54"),
    combo(&[Pads(1, 16)], Pads(1, 16), "chain the patterns between", "PTN SELECT", "11"),
    combo(&[Variations], Variations, "play both", "", "11"),
    combo(&[Tracks], Tracks, "select both", "LAST", "11"),
    combo(&[Button(TR_REC)], Variations, "record there", "TR-REC", "11, 15, 54"),
    combo(&[Button(TR_REC)], ACCENT_LEVEL, "master probability", "", "17"),
    combo(&[Button(TR_REC)], Button(PAD), "record the inst pad or not", "TR-REC, an instrument selected", "21, 55"),
    combo(&[Button(SUB)], Value, "divisions", "", "19, 21, 22, 54"),
    combo(&[Button(SUB)], Pads(1, 16), "sub step", "TR-REC, an instrument selected; a tap on SUB keeps it on", "19, 21, 22, 54"),
    combo(&[Button(MOTION_ON)], Button(CLEAR), "clear motion", "", "16, 54"),
    combo(&[Button(MOTION_ON)], Tracks, "clear the track's motion", "", "16, 54"),
    combo(&[Button(MOTION_ON)], Variations, "clear the variation's motion", "", "16, 54"),
    combo(&[Button(MOTION_ON)], AnyKnob, "clear the knob's motion", "", "16, 54"),
    combo(&[Button(MOTION_REC)], AnyKnob, "record motion while held", "while playing", "16"),
    combo(&[Button(INST_PLAY)], Pads(12, 13), "keep the roll on", "", "22"),
    combo(&[Button(INST_PLAY), Pads(12, 13)], Pads(1, 11), "roll that goes on", "", "22, 55"),
    combo(&[Pads(12, 13)], Pads(1, 11), "play a roll", "INST PLAY", "6, 22, 55"),
    combo(&[Button(AUTO_FILL)], Pads(14, 16), "fill in", "", "13, 54"),
    combo(&[Button(AUTO_FILL)], Variations, "variation as fill in", "", "13, 54"),
    combo(&[Button(MANUAL_TRIG)], Value, "scatter depth", "fill in type SCATTER", "11, 13, 54"),
    combo(&[Button(MUTE)], Tracks, "mute", "", "13, 55"),
    combo(&[Button(MUTE)], Button(CLEAR), "unmute all", "", "13"),
    combo(&[Button(MUTE)], Button(UTILITY), "mark tempo", "", "14, 55"),
    combo(&[Button(MUTE)], Button(COPY), "marked tempo", "", "14, 55"),
    combo(&[Button(WRITE)], Button(PTN_SELECT), "save pattern", "", "18, 31, 55"),
    combo(&[Button(WRITE)], Button(KIT), "save kit", "", "18, 31, 55"),
    combo(&[Button(COPY)], Button(PTN_SELECT), "copy pattern", "", "18, 55"),
    combo(&[Button(COPY)], Button(KIT), "copy kit", "", "18, 24, 55"),
    combo(&[Button(COPY)], Button(INST), "copy inst", "", "18, 55"),
    combo(&[Button(COPY)], Tracks, "copy track", "", "18, 55"),
    combo(&[Button(COPY)], Variations, "copy variation", "", "18, 55"),
    combo(&[Button(CLEAR)], Pads(1, 16), "delete pattern", "PTN SELECT", "12, 18, 55"),
    combo(&[Button(CLEAR)], Variations, "clear variation", "", "12, 18, 55"),
    combo(&[Button(CLEAR)], Menu("Device > Restart", "⌘R"), "factory reset", "", "48"),
    combo(&[Button(UTILITY)], Button(PTN_SELECT), "reload pattern", "", "55"),
    combo(&[Button(UTILITY)], Button(KIT), "reload controllers", "", "55"),
    combo(&[Button(UTILITY)], Button(INST), "reload the inst's controllers", "INST screen, so press INST first (the manual doesn't say)", "55"),
    combo(&[Button(UTILITY)], Variations, "reload variation", "", "55"),
    combo(&[Button(UTILITY)], Tracks, "reload track", "", "55"),
    combo(&[Button(UTILITY)], AnyKnob, "reload that knob", "", "15, 18"),
    combo(&[Button(UTILITY), Button(SAMPLE)], Tracks, "reload that inst", "", "12, 55"),
    combo(&[Button(UTILITY), Button(SAMPLE)], Button(INST), "reload every inst", "", "12, 55"),
    combo(&[Button(SAMPLE)], Tracks, "random inst", "", "12, 55"),
    combo(&[Button(SAMPLE)], Button(INST), "random kit", "", "12, 55"),
    combo(&[Button(KIT)], Button(INST), "search tones", "", "32"),
    combo(&[Button(KIT)], REVERB, "reverb time", "", "54"),
    combo(&[Button(KIT)], DELAY, "delay into reverb", "", "54"),
    combo(&[Button(ENTER)], Value, "change the value, or steps of 10", "", "17, 32, 54, 55"),
    combo(&[Button(CTRL_SELECT)], Tracks, "what its CTRL does", "", "14, 54"),
    combo(&[Button(CTRL_SELECT)], AnyKnob, "choose what CTRL does", "CTRL knobs", "14, 54"),
    combo(&[Button(CTRL_SELECT)], FX, "choose what MASTER FX does", "", "14, 54"),
    combo(&[Tracks], Pads(1, 16), "alternate sound, or keep a step loop on", "", "19, 22, 23, 54, 55"),
    combo(&[Tracks], Button(CLEAR), "clear track", "", "12, 18, 19, 21, 55"),
    combo(&[Tracks], REVERB, "reverb send", "", "13, 54"),
    combo(&[Tracks], DELAY, "delay send", "", "13, 54"),
    combo(&[Tracks], FX, "inst FX", "", "37, 54"),
    combo(&[Button(TRACK + 9)], Button(TRACK + 10), "trigger out steps", "", "5, 19, 54"),
    combo(&[Tracks], Tracks, "group them", "KIT edit, once a long press shows INST GROUP", "24, 55"),
    combo(&[Pads(1, 16)], ACCENT_LEVEL, "step velocity", "TR-REC", "19, 54"),
    combo(&[Pads(1, 16)], AnyKnob, "step motion", "TR-REC", "16"),
    combo(&[Pads(1, 16)], Button(COPY), "previous step value", "TR-REC, after a long press", "16, 20"),
    combo(&[Pads(1, 16)], Button(UTILITY), "next step value", "TR-REC, after a long press", "16, 20"),
    combo(&[Pads(1, 16)], Button(CLEAR), "clear step value", "TR-REC, after a long press", "16, 20"),
    combo(&[Pads(1, 16)], Value, "step value, or roll", "TR-REC after a long press, or step loop", "16, 23, 55"),
    combo(&[Pads(1, 16)], Button(SUB), "roll", "step loop", "23"),
];

/// What can be done with exactly the buttons that are down.
pub fn next(down: &[u8]) -> impl Iterator<Item = &'static Combo> {
    let down = down.to_vec();
    COMBOS.iter().filter(move |c| {
        c.hold.len() == down.len() && c.hold.iter().all(|p| down.iter().any(|id| p.buttons().contains(id))) && down.iter().all(|id| c.hold.iter().any(|p| p.buttons().contains(id)))
    })
}

#[cfg(test)]
mod tests;
