//! Joins the simulated computer on the USB cable to the Mac: while it can use the device's MIDI, other
//! Mac programs see ports for it. The Mac's own USB has no part in this.
use crate::io::usb::host::Device;
use crate::io::usb::midi::Joiner;
use crate::machine::Machine;
use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

/// MIDI from another program: when it came, the cable and the bytes.
pub type Incoming = (Instant, u8, Vec<u8>);

/// Ports for whichever device the simulated computer has found. They close when it goes away.
pub struct UsbPorts {
    client: coremidi::Client,
    /// The device's MIDI cables and the names of their ports.
    names: Vec<String>,
    device: Option<Device>,
    sources: Vec<coremidi::VirtualSource>,
    destinations: Vec<coremidi::VirtualDestination>,
    to: Sender<Incoming>,
    from: Receiver<Incoming>,
    joiner: Joiner,
    stamps: Stamps,
    /// Messages that wait for their turn, with their cable.
    waiting: VecDeque<(usize, Vec<u8>)>,
    allowance: Allowance,
    began: Instant,
    began_at: u64,
    /// Why the ports couldn't be opened.
    pub failure: Option<String>,
}

/// Port names for a device's cables. Each ends in "(emulator)", so that none can be taken for the real
/// device's. A TR-8S calls its second one CTRL.
pub fn port_names(device: &Device) -> Vec<String> {
    const ROLAND: u16 = 0x0582;
    let cables = device.midi.map_or(0, |m| m.cables_to.max(m.cables_from));
    let name = |cable| match cable {
        0 => format!("{} (emulator)", device.name),
        1 if device.vendor == ROLAND => format!("{} CTRL (emulator)", device.name),
        n => format!("{} {} (emulator)", device.name, n + 1),
    };
    (0..cables).map(name).collect()
}

impl UsbPorts {
    pub fn new() -> Result<UsbPorts, String> {
        let client = coremidi::Client::new("TR-8S Emulator USB").map_err(|e| format!("CoreMIDI error {e}"))?;
        let (to, from) = channel();
        Ok(UsbPorts {
            client, names: vec![], device: None, sources: vec![], destinations: vec![], to, from,
            joiner: Joiner::default(), stamps: Stamps::default(), waiting: VecDeque::new(), allowance: Allowance::default(), began: Instant::now(), began_at: host_time(), failure: None,
        })
    }

    /// The ports now open.
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// CoreMIDI's numbers for the ports that go both ways: the one to listen to and the one to send to.
    pub fn ids(&self) -> Vec<(u32, u32)> {
        self.sources.iter().zip(&self.destinations).filter_map(|(s, d)| Some((s.unique_id()?, d.unique_id()?))).collect()
    }

    /// Opens or closes ports if the device has changed, and says whether it did.
    pub fn follow(&mut self, device: Option<&Device>) -> bool {
        if self.device.as_ref() == device {
            return false;
        }
        self.sources.clear();
        self.destinations.clear();
        self.names.clear();
        self.joiner = Joiner::default();
        self.waiting.clear();
        // macOS counts for each port, and these will be new ones.
        self.allowance = Allowance::default();
        self.failure = None;
        self.received().for_each(drop);
        self.device = device.cloned();
        if let Some(device) = device
            && let Err(e) = self.open(device)
        {
            self.failure = Some(format!("CoreMIDI error {e}"));
        }
        true
    }

    fn open(&mut self, device: &Device) -> Result<(), i32> {
        let Some(midi) = device.midi else { return Ok(()) };
        for (cable, name) in (0u8..).zip(port_names(device)) {
            if cable < midi.cables_from {
                let source = self.client.virtual_source(&name)?;
                describe(&source, &name, "out", device);
                self.sources.push(source);
            }
            if cable < midi.cables_to {
                let to = self.to.clone();
                let destination = self.client.virtual_destination(&name, move |packets| {
                    let now = Instant::now();
                    // Nobody listens once the ports are gone.
                    packets.iter().for_each(|p| drop(to.send((now, cable, p.data().to_vec()))));
                })?;
                describe(&destination, &name, "in", device);
                self.destinations.push(destination);
            }
            self.names.push(name);
        }
        Ok(())
    }

    /// What other programs sent since the last call.
    pub fn received(&self) -> impl Iterator<Item = Incoming> {
        self.from.try_iter()
    }

    /// Passes on what the device sent, as `Machine::take_usb_timed` gives it. Call it often even with
    /// nothing new, as messages may be waiting.
    pub fn send(&mut self, events: &[(f64, u8, Vec<u8>)]) {
        for (at, cable, bytes) in events {
            let Some(message) = self.joiner.join(*cable, bytes) else { continue };
            let cable = *cable as usize;
            let now = self.now();
            let stamp = self.stamps.at(*at, now);
            // Only system exclusive messages are long, and on their cable only real-time ones may pass them.
            let short = (0x80..0xf0).contains(&message[0]) || (0xf1..0xf7).contains(&message[0]);
            if message[0] >= 0xf8 || short && self.waiting.iter().all(|w| w.0 != cable) {
                self.allowance.spend(1.0, now);
                self.pass_on(cable, &message, stamp);
            } else {
                self.waiting.push_back((cable, message));
            }
        }
        let now = self.now();
        while let Some((cable, message)) = self.waiting.pop_front_if(|w| self.allowance.take(packets(&w.1), now)) {
            self.pass_on(cable, &message, now);
        }
    }

    /// Milliseconds since this was made.
    fn now(&self) -> f64 {
        self.began.elapsed().as_secs_f64() * 1000.0
    }

    fn pass_on(&self, cable: usize, message: &[u8], at: f64) {
        if let Some(source) = self.sources.get(cable) {
            // It fails only if the MIDI server has stopped, which every port on the Mac shares.
            let _ = source.received(&coremidi::PacketBuffer::new(self.began_at + ticks(at), message));
        }
    }

    /// Everything a running machine needs, for callers with nothing of their own to do in between.
    pub fn exchange(&mut self, m: &mut Machine) -> bool {
        let changed = self.follow(m.bus.io.usb.host.device());
        for (_, cable, bytes) in self.from.try_iter() {
            m.usb_send(cable, &bytes);
        }
        let events = m.take_usb_timed();
        self.send(&events);
        changed
    }
}

/// Lets music programs know a port again the next time it opens. All of it is optional.
fn describe(port: &coremidi::Object, name: &str, way: &str, device: &Device) {
    // FNV-1a. If two emulators run at once, the second one's ports keep the numbers macOS gave them.
    let id = format!("tr8s-emu {way} {name}").bytes().fold(0x811c_9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193));
    let _ = port.set_property_integer("uniqueID", (id >> 1 | 1) as i32);
    let _ = port.set_property_string("manufacturer", &device.maker_name);
    let _ = port.set_property_string("model", &device.name);
}

/// CoreMIDI's own packets for a message: six bytes of system exclusive in each.
fn packets(message: &[u8]) -> f64 {
    message.len().div_ceil(6) as f64
}

/// Keeps ports from sending so much that macOS takes them for a feedback loop, and mutes them for as
/// long as they are open. On macOS 26.7.5, 260-byte messages were let through at 1700 packets a second,
/// and at 1000 after a burst of 4000; 1000 after a burst of 8000 was muted within 6 seconds, as was a
/// steady 2000 within 8. USB carries far more than that. The device doesn't notice the wait.
struct Allowance {
    packets: f64,
    since: f64,
}

const BURST: f64 = 3000.0;
const PER_MS: f64 = 1.0;

impl Default for Allowance {
    fn default() -> Self {
        Allowance { packets: BURST, since: 0.0 }
    }
}

impl Allowance {
    fn spend(&mut self, packets: f64, now: f64) {
        self.packets = (self.packets + (now - self.since) * PER_MS).min(BURST) - packets;
        self.since = now;
    }

    /// Spends that many packets if they are there. A message longer than a burst waits for a full one.
    fn take(&mut self, packets: f64, now: f64) -> bool {
        self.spend(0.0, now);
        let enough = self.packets >= packets.min(BURST);
        if enough {
            self.packets -= packets;
        }
        enough
    }
}

/// Says when messages were sent. The emulator runs in bursts, so messages leave in bursts too. Programs
/// that read the time stamps, as most that follow a clock do, get the even timing back.
#[derive(Default)]
struct Stamps {
    /// Real less emulated milliseconds, and when that was decided.
    offset: Option<(f64, f64)>,
    last: f64,
}

/// A larger change than this comes from a pause or a skip, not from bursts.
const MOST: f64 = 50.0;

impl Stamps {
    /// The real time, never later than `now`, for a message that left at `emulated`.
    fn at(&mut self, emulated: f64, now: f64) -> f64 {
        let most = now - emulated;
        let offset = match self.offset {
            // Creep on, as the two clocks drift.
            Some((o, since)) => o + (now - since) * 0.001,
            None => most,
        };
        let offset = if offset < most - MOST { most } else { offset.min(most) };
        self.offset = Some((offset, now));
        self.last = (emulated + offset).max(self.last).min(now);
        self.last
    }
}

unsafe extern "C" {
    fn mach_absolute_time() -> u64;
    fn mach_timebase_info(info: *mut [u32; 2]) -> i32;
}

/// The clock that CoreMIDI's time stamps use.
fn host_time() -> u64 {
    // SAFETY: reads a clock.
    unsafe { mach_absolute_time() }
}

/// Milliseconds in units of that clock.
fn ticks(ms: f64) -> u64 {
    let mut base = [1u32; 2];
    // SAFETY: fills in the two words it is given.
    unsafe { mach_timebase_info(&mut base) };
    (ms * 1e6 * base[1] as f64 / base[0] as f64) as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::usb::host::Midi;
    use std::time::Duration;

    #[test]
    fn a_clock_sent_in_bursts_gets_even_time_stamps() {
        let mut stamps = Stamps::default();
        // A clock every 21 ms, from an emulator that does 10 ms of work at a time.
        let at: Vec<f64> = (1..200).map(|n| n as f64 * 21.0).map(|t| stamps.at(t, (t / 10.0).ceil() * 10.0 + 3.0)).collect();
        let gaps: Vec<f64> = at.windows(2).skip(12).map(|w| w[1] - w[0]).collect();
        assert!(gaps.iter().all(|g| (20.0..22.0).contains(g)), "{gaps:?}");
    }

    #[test]
    fn time_stamps_follow_a_pause_and_never_run_ahead() {
        let mut stamps = Stamps::default();
        assert_eq!(stamps.at(1000.0, 1000.0), 1000.0);
        assert_eq!(stamps.at(1100.0, 6100.0), 6100.0);
        assert_eq!(stamps.at(1200.0, 6150.0), 6150.0);
    }

    #[test]
    fn long_messages_are_held_to_what_macos_allows() {
        let mut allowance = Allowance::default();
        let mut sent = |from: u32, to: u32| (from..to).filter(|&ms| allowance.take(44.0, ms as f64)).count();
        // One 260-byte message each millisecond uses up the burst, and then they are spaced out.
        assert_eq!(sent(0, 60), 60);
        let rest = sent(60, 10_060);
        assert!((230..=240).contains(&rest), "{rest}");
        // One that is longer than any burst goes too, and the next waits for it.
        let mut allowance = Allowance::default();
        assert!(allowance.take(5000.0, 0.0));
        assert!(!allowance.take(1.0, 1999.0) && allowance.take(1.0, 2001.0));
    }

    #[test]
    fn other_programs_exchange_long_messages_with_the_device() {
        let name = format!("test {}", std::process::id());
        let midi = Midi { to_device: 3, from_device: 4, packet: 512, cables_to: 2, cables_from: 2 };
        let device = Device { vendor: 0x0582, name: name.clone(), midi: Some(midi), ..Default::default() };
        let mut ports = UsbPorts::new().unwrap();
        assert!(ports.follow(Some(&device)));
        assert!(!ports.follow(Some(&device)));
        assert_eq!((&ports.failure, ports.names()), (&None, &[format!("{name} (emulator)"), format!("{name} CTRL (emulator)")][..]));

        let client = coremidi::Client::new("TR-8S test").unwrap();
        let out = client.output_port("out").unwrap();
        let find = || coremidi::Destinations.into_iter().find(|d| d.name().as_ref() == Some(&format!("{name} CTRL (emulator)")));
        let long: Vec<u8> = std::iter::once(0xf0).chain((0..5000).map(|n| n as u8 & 0x7f)).chain([0xf7]).collect();
        out.send(&find().expect("the port is listed"), &coremidi::PacketBuffer::new(0, &long)).unwrap();
        let mut got = vec![];
        while got.len() < long.len() {
            let (_, cable, bytes) = ports.from.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(cable, 1);
            got.extend(bytes);
        }
        assert_eq!(got, long);

        // The other way it leaves in USB's small pieces.
        let (tx, rx) = channel();
        let source = coremidi::Source::from_name(&ports.names()[0]).expect("the port is listed");
        let input = client.input_port("in", move |packets| packets.iter().for_each(|p| drop(tx.send((p.timestamp(), p.data().to_vec()))))).unwrap();
        input.connect_source(&source).unwrap();
        let before = host_time();
        let events: Vec<_> = long.chunks(3).map(|b| (0.0, 0, b.to_vec())).collect();
        ports.send(&events);
        let mut got = vec![];
        while got.len() < long.len() {
            let (stamp, bytes) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!((before..=host_time()).contains(&stamp));
            got.extend(bytes);
        }
        assert_eq!(got, long);

        assert!(ports.follow(None));
        assert!(ports.names().is_empty() && find().is_none());
    }
}
