//! A port that other Mac programs can send MIDI to, wired to the TR-8S's MIDI IN socket.
use std::collections::VecDeque;
use std::time::Instant;

pub const NAME: &str = "TR-8S Emulator";

/// Closes when dropped.
pub struct Port {
    _port: coremidi::VirtualDestination,
    _client: coremidi::Client,
}

impl Port {
    /// `take` gets the bytes as they arrive, on another thread.
    pub fn open(name: &str, take: impl Fn(Instant, Vec<u8>) + Send + 'static) -> Result<Port, String> {
        let fail = |e| format!("CoreMIDI error {e}");
        let client = coremidi::Client::new(name).map_err(fail)?;
        let port = client.virtual_destination(name, move |packets| {
            let now = Instant::now();
            packets.iter().for_each(|p| take(now, p.data().to_vec()));
        });
        Ok(Port { _port: port.map_err(fail)?, _client: client })
    }
}

/// Keeps the gaps between messages. The emulator runs in bursts, a sound buffer at a time, so
/// passing them on at once would make a clock's tempo jump about.
pub struct Timing<T> {
    /// Emulated less real milliseconds that messages are given, and when that was decided.
    offset: Option<(f64, f64)>,
    waiting: VecDeque<(f64, T)>,
}

impl<T> Default for Timing<T> {
    fn default() -> Self {
        Timing { offset: None, waiting: VecDeque::new() }
    }
}

/// More delay than this comes from a pause or a skip, not from bursts.
const MOST: f64 = 50.0;

impl<T> Timing<T> {
    /// A message came at `real` milliseconds and is looked at when the emulated time is `now`.
    pub fn push(&mut self, real: f64, now: f64, message: T) {
        let least = now - real;
        let offset = match self.offset {
            // Creep back, as the two clocks drift.
            Some((o, since)) => o - (real - since).max(0.0) * 0.001,
            None => least,
        };
        let offset = if offset > least + MOST { least } else { offset.max(least) };
        self.offset = Some((offset, real));
        let last = self.waiting.back().map_or(0.0, |w| w.0);
        self.waiting.push_back(((real + offset).max(last), message));
    }

    /// The next message due by `now`, in emulated milliseconds.
    pub fn due(&mut self, now: f64) -> Option<T> {
        self.waiting.pop_front_if(|w| w.0 <= now).map(|w| w.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_steady_clock_stays_steady_through_bursts() {
        let mut timing = Timing::default();
        let mut came = vec![];
        let mut sent = 0;
        // The emulator does 10 ms of work at a time; clocks come every 21 ms.
        for ms in 0..4000 {
            while sent * 21 <= ms {
                timing.push((sent * 21) as f64, (ms / 10 * 10) as f64, vec![0xf8]);
                sent += 1;
            }
            if ms % 10 == 9 {
                for now in ms - 9..=ms {
                    while timing.due(now as f64).is_some() {
                        came.push(now);
                    }
                }
            }
        }
        // Once it has seen the longest wait.
        let gaps: Vec<_> = came.windows(2).skip(12).map(|w| w[1] - w[0]).collect();
        assert!(gaps.len() > 170 && gaps.iter().all(|g| (20..=22).contains(g)), "{gaps:?}");
    }

    #[test]
    fn a_pause_does_not_delay_what_follows() {
        let mut timing = Timing::default();
        timing.push(1000.0, 1000.0, vec![1]);
        assert_eq!(timing.due(1000.0), Some(vec![1]));
        // Emulated time stood still for five seconds.
        timing.push(6100.0, 1100.0, vec![2]);
        assert_eq!(timing.due(1099.0), None);
        assert_eq!(timing.due(1100.0), Some(vec![2]));
    }

    #[test]
    fn other_programs_can_send_to_the_port() {
        let name = format!("TR-8S test {}", std::process::id());
        let (tx, rx) = std::sync::mpsc::channel();
        let _port = Port::open(&name, move |_, bytes| tx.send(bytes).unwrap()).unwrap();
        let client = coremidi::Client::new("TR-8S test sender").unwrap();
        let out = client.output_port("out").unwrap();
        let to = coremidi::Destinations.into_iter().find(|d| d.name().as_deref() == Some(&name)).expect("the port is listed");
        out.send(&to, &coremidi::PacketBuffer::new(0, &[0x99, 36, 127])).unwrap();
        assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap(), [0x99, 36, 127]);
    }
}
