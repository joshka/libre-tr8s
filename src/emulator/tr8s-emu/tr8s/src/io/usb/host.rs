//! A computer at the other end of the USB cable. It finds out what the device is, as any computer
//! would, chooses its configuration and exchanges MIDI with it.
use super::midi::Packer;
use super::{Answer, Usb};
use std::collections::VecDeque;

/// Time for the plug to settle, and for the reset that follows, in milliseconds.
const SETTLE: u64 = 100;
const RESET: u64 = 10;
/// How long a request may take before the computer gives up.
const PATIENCE: u64 = 1000;
const LANGUAGE: u16 = 0x0409;

const DEVICE: u8 = 1;
const CONFIGURATION: u8 = 2;
const STRING: u8 = 3;

/// What the device said about itself.
#[derive(Default, Clone, Debug, PartialEq)]
pub struct Device {
    pub vendor: u16,
    pub product: u16,
    pub maker_name: String,
    pub name: String,
    pub configuration: Vec<u8>,
    /// Endpoint numbers and packet size for MIDI to and from the device.
    pub midi: Option<Midi>,
}

#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub struct Midi {
    pub to_device: usize,
    pub from_device: usize,
    pub packet: usize,
    /// How many cables, each like a MIDI socket, go each way.
    pub cables_to: u8,
    pub cables_from: u8,
}

#[derive(Default, Clone, Copy, PartialEq, Debug)]
enum Phase {
    /// No device, or none that has its pull-up on.
    #[default]
    Nothing,
    Settling,
    Resetting,
    Asking,
    Ready,
    Failed,
}

#[derive(Default)]
enum Stage {
    #[default]
    Setup,
    Data,
    Status,
}

#[derive(Default)]
struct Request {
    setup: [u8; 8],
    stage: Stage,
    answer: Vec<u8>,
    since: u64,
}

#[derive(Default)]
pub struct Host {
    plugged: bool,
    phase: Phase,
    /// When to act next, if waiting.
    due: Option<u64>,
    request: Request,
    asked: usize,
    device: Device,
    to_send: VecDeque<[u8; 4]>,
    packers: [Packer; 16],
    /// Interface settings to choose: interface and setting.
    to_choose: VecDeque<[u8; 2]>,
    /// MIDI events from the device, with the cycle each arrived.
    pub received: Vec<(u64, [u8; 4])>,
    pub failure: Option<String>,
}

fn get(kind: u8, index: u8, language: u16, length: u16) -> [u8; 8] {
    let ([l0, l1], [n0, n1]) = (language.to_le_bytes(), length.to_le_bytes());
    [0x80, 6, index, kind, l0, l1, n0, n1]
}

impl Host {
    /// Whether the cable is in, which the device sees as power on its socket.
    pub fn plugged(&self) -> bool {
        self.plugged
    }

    pub fn plug(&mut self, plugged: bool) {
        if plugged != self.plugged {
            *self = Host { plugged, received: std::mem::take(&mut self.received), ..Default::default() };
        }
    }

    /// The device, once it can be used.
    pub fn device(&self) -> Option<&Device> {
        (self.phase == Phase::Ready).then_some(&self.device)
    }

    /// Queue MIDI bytes for one of the device's cables.
    pub fn send(&mut self, cable: u8, bytes: &[u8]) {
        self.to_send.extend(self.packers[cable as usize & 15].pack(cable, bytes));
    }

    /// Choose an interface's setting, as a computer does to start or stop audio. The samples go
    /// through `dsp::usb`, not in packets.
    pub fn choose(&mut self, interface: u8, setting: u8) {
        self.to_choose.push_back([interface, setting]);
    }

    pub fn next_event(&self) -> u64 {
        self.due.unwrap_or(u64::MAX)
    }

    fn enter(&mut self, phase: Phase, due: Option<u64>) {
        (self.phase, self.due) = (phase, due);
    }

    pub(super) fn poll(&mut self, usb: &mut Usb, now: u64, hz: u64) {
        let ms = hz / 1000;
        if !self.plugged || !usb.attached() {
            if self.phase != Phase::Nothing {
                self.enter(Phase::Nothing, None);
                self.device = Device::default();
                self.to_send.clear();
                self.packers = Default::default();
                self.to_choose.clear();
            }
            return;
        }
        if self.phase == Phase::Nothing {
            self.enter(Phase::Settling, Some(now + SETTLE * ms));
        }
        if self.phase == Phase::Ready && self.due.is_none() && self.work(usb) {
            // The next microframe.
            let frame = hz / 8000;
            self.due = Some((now / frame + 1) * frame);
        }
        if self.due.is_none_or(|d| now < d) {
            return;
        }
        match self.phase {
            Phase::Settling => {
                usb.bus_reset();
                self.enter(Phase::Resetting, Some(now + RESET * ms));
            }
            Phase::Resetting => {
                usb.speed_known();
                self.asked = 0;
                self.failure = None;
                self.ask(now + ms);
                self.phase = Phase::Asking;
            }
            Phase::Asking => {
                self.due = Some(now + hz / 8000);
                if let Err(e) = self.transact(usb, now, ms) {
                    self.failure = Some(e);
                    self.enter(Phase::Failed, None);
                }
            }
            Phase::Ready => {
                self.exchange(usb, now);
                self.due = None;
                if self.work(usb) {
                    self.due = Some(now + hz / 8000);
                }
            }
            Phase::Nothing | Phase::Failed => self.due = None,
        }
    }

    /// Sends the next of the questions that make up enumeration.
    fn ask(&mut self, at: u64) {
        let d = &self.device.configuration;
        let total = if d.len() >= 4 { u16::from_le_bytes([d[2], d[3]]) } else { 0 };
        let setup = match self.asked {
            0 => get(DEVICE, 0, 0, 64),
            1 => [0, 5, 1, 0, 0, 0, 0, 0],
            2 => get(DEVICE, 0, 0, 18),
            3 => get(CONFIGURATION, 0, 0, 9),
            4 => get(CONFIGURATION, 0, 0, total),
            5 => get(STRING, 0, 0, 255),
            6 => get(STRING, 1, LANGUAGE, 255),
            7 => get(STRING, 2, LANGUAGE, 255),
            _ => [0, 9, d.get(5).copied().unwrap_or(1), 0, 0, 0, 0, 0],
        };
        self.request = Request { setup, since: at, ..Default::default() };
        self.due = Some(at);
    }

    /// One packet of the request in hand.
    fn transact(&mut self, usb: &mut Usb, now: u64, ms: u64) -> Result<(), String> {
        let r = &mut self.request;
        let wanted = u16::from_le_bytes([r.setup[6], r.setup[7]]) as usize;
        let refused = || format!("the device refused request {:02x?}", r.setup);
        if now > r.since + PATIENCE * ms {
            return Err(format!("no answer to request {:02x?}", r.setup));
        }
        match r.stage {
            Stage::Setup => match usb.answer_setup(&r.setup) {
                Some(Answer::Ack(())) => return self.answered(now, ms),
                Some(_) => return Err(refused()),
                None => {
                    usb.setup(r.setup);
                    r.stage = Stage::Data;
                }
            },
            Stage::Data => match usb.take(0) {
                Answer::Ack(p) => {
                    r.answer.extend(&p);
                    if p.len() < 64 || r.answer.len() >= wanted {
                        r.stage = Stage::Status;
                    }
                }
                Answer::Nak => {}
                Answer::Stall => return Err(refused()),
            },
            Stage::Status => match usb.give(0, &[]) {
                Answer::Ack(()) => return self.answered(now, ms),
                Answer::Nak => {}
                Answer::Stall => return Err(refused()),
            },
        }
        Ok(())
    }

    fn answered(&mut self, now: u64, ms: u64) -> Result<(), String> {
        let answer = std::mem::take(&mut self.request.answer);
        let text = |a: &[u8]| {
            let units: Vec<u16> = a.get(2..).unwrap_or(&[]).chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            String::from_utf16_lossy(&units).trim_end_matches('\0').to_string()
        };
        match self.asked {
            0 | 2 => {
                if answer.len() != 18 || answer[..2] != [18, DEVICE] {
                    return Err(format!("odd device descriptor {answer:02x?}"));
                }
                self.device.vendor = u16::from_le_bytes([answer[8], answer[9]]);
                self.device.product = u16::from_le_bytes([answer[10], answer[11]]);
            }
            3 | 4 => {
                let whole = answer.get(2..4).map_or(0, |l| u16::from_le_bytes([l[0], l[1]]) as usize);
                if answer.len() < 9 || answer[1] != CONFIGURATION || answer.len() != if self.asked == 3 { 9 } else { whole } {
                    return Err(format!("odd configuration {answer:02x?}"));
                }
                self.device.midi = find_midi(&answer);
                self.device.configuration = answer;
            }
            6 => self.device.maker_name = text(&answer),
            7 => self.device.name = text(&answer),
            8 => {
                self.enter(Phase::Ready, None);
                return Ok(());
            }
            _ => {}
        }
        self.asked += 1;
        self.ask(now + ms);
        Ok(())
    }

    /// Whether a packet could move now.
    fn work(&self, usb: &Usb) -> bool {
        if !self.to_choose.is_empty() {
            return true;
        }
        let Some(m) = self.device.midi else { return false };
        usb.eps[m.from_device].sent.is_some() || !self.to_send.is_empty() && usb.eps[m.to_device].received.is_none()
    }

    fn exchange(&mut self, usb: &mut Usb, now: u64) {
        if let Some([interface, setting]) = self.to_choose.pop_front() {
            if usb.answer_setup(&[1, 11, setting, 0, interface, 0, 0, 0]) != Some(Answer::Ack(())) {
                self.failure = Some(format!("the device refused setting {setting} of interface {interface}"));
            }
        }
        let Some(m) = self.device.midi else { return };
        if let Answer::Ack(packet) = usb.take(m.from_device) {
            self.received.extend(packet.chunks_exact(4).map(|e| (now, e.try_into().unwrap())));
        }
        let n = self.to_send.len().min(m.packet / 4);
        if n > 0 {
            let packet: Vec<u8> = self.to_send.iter().take(n).flatten().copied().collect();
            if usb.give(m.to_device, &packet) == Answer::Ack(()) {
                self.to_send.drain(..n);
            }
        }
    }
}

/// The two bulk endpoints of the first MIDI interface: USB's own kind, or Roland's, which its driver
/// looks for.
fn find_midi(configuration: &[u8]) -> Option<Midi> {
    let mut midi = Midi { cables_to: 1, cables_from: 1, ..Default::default() };
    let mut sends = false;
    let mut inside = false;
    let mut rest = configuration;
    while rest.len() > 1 && (2..=rest.len()).contains(&(rest[0] as usize)) {
        let (d, after) = rest.split_at(rest[0] as usize);
        match d[1] {
            4 if d.len() >= 9 => inside = d[3] == 0 && d[6] == 3 && matches!(d[5], 0x01 | 0xff),
            5 if inside && d.len() >= 7 && d[3] & 3 == 2 => {
                let number = (d[2] & 15) as usize;
                sends = d[2] & 0x80 != 0;
                if !sends { midi.to_device = number } else { midi.from_device = number }
                midi.packet = u16::from_le_bytes([d[4], d[5]]) as usize & 0x7ff;
            }
            // Roland's: cables from the device and to it, as Linux reads it (snd_usbmidi_detect_roland).
            0x24 if inside && d.len() >= 6 && d[2..4] == [0xf1, 2] => (midi.cables_from, midi.cables_to) = (d[4].clamp(1, 16), d[5].clamp(1, 16)),
            // USB's own: the jacks of the endpoint before.
            0x25 if inside && d.len() >= 4 && d[2] == 1 => *(if sends { &mut midi.cables_from } else { &mut midi.cables_to }) = d[3].clamp(1, 16),
            _ => {}
        }
        rest = after;
    }
    (midi.to_device.clamp(3, 14) == midi.to_device && midi.from_device.clamp(3, 14) == midi.from_device).then_some(midi)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_number_of_cables_comes_from_either_kind_of_descriptor() {
        // Roland's says it for the interface: 2 each way.
        let roland = [9, 4, 3, 0, 2, 0xff, 3, 0, 0, 6, 0x24, 0xf1, 2, 2, 2, 7, 5, 3, 2, 0, 2, 1, 7, 5, 0x84, 2, 0, 2, 0];
        assert_eq!(find_midi(&roland), Some(Midi { to_device: 3, from_device: 4, packet: 512, cables_to: 2, cables_from: 2 }));
        // USB's own says it for each endpoint: 1 to the device and 3 from it.
        let usual = [9, 4, 1, 0, 2, 1, 3, 0, 0, 7, 5, 3, 2, 0, 2, 0, 5, 0x25, 1, 1, 1, 7, 5, 0x84, 2, 0, 2, 0, 7, 0x25, 1, 3, 1, 2, 3];
        assert_eq!(find_midi(&usual), Some(Midi { to_device: 3, from_device: 4, packet: 512, cables_to: 1, cables_from: 3 }));
    }
}
