//! MIDI as bytes on one side and as USB-MIDI events, four bytes each, on the other.
use std::collections::BTreeMap;

/// Turns a stream of MIDI bytes for one cable into events. Messages may come in pieces.
#[derive(Default)]
pub struct Packer {
    /// The status that data bytes belong to; 0xf0 inside a system exclusive message.
    status: u8,
    pending: Vec<u8>,
}

/// Data bytes that follow a status byte.
fn length(status: u8) -> usize {
    match status {
        0xc0..=0xdf | 0xf1 | 0xf3 => 1,
        0x80..=0xef | 0xf2 => 2,
        _ => 0,
    }
}

impl Packer {
    pub fn pack(&mut self, cable: u8, bytes: &[u8]) -> Vec<[u8; 4]> {
        let mut out = vec![];
        let mut event = |code: u8, bytes: &[u8]| {
            let mut e = [cable << 4 | code, 0, 0, 0];
            e[1..=bytes.len()].copy_from_slice(bytes);
            out.push(e);
        };
        for &b in bytes {
            match b {
                // Real-time messages may stand inside any other.
                0xf8.. => event(0xf, &[b]),
                0xf7 if self.status == 0xf0 => {
                    self.pending.push(b);
                    // Codes 5, 6 and 7 end a message with 1, 2 or 3 bytes; 4 goes on.
                    event(4 + self.pending.len() as u8, &self.pending);
                    *self = Packer::default();
                }
                0x80.. => {
                    self.status = b;
                    self.pending.clear();
                    match b {
                        0xf0 => self.pending.push(b),
                        0xf4.. => {
                            self.status = 0;
                            if b == 0xf6 {
                                event(5, &[b]);
                            }
                        }
                        _ => {}
                    }
                }
                _ if self.status == 0 => {}
                _ => {
                    self.pending.push(b);
                    if self.status == 0xf0 {
                        if self.pending.len() == 3 {
                            event(4, &self.pending);
                            self.pending.clear();
                        }
                    } else if self.pending.len() == length(self.status) {
                        let code = if self.status < 0xf0 { self.status >> 4 } else { 1 + self.pending.len() as u8 };
                        event(code, &[&[self.status], &self.pending[..]].concat());
                        self.pending.clear();
                        if self.status >= 0xf0 {
                            self.status = 0;
                        }
                    }
                }
            }
        }
        out
    }
}

/// The cable and MIDI bytes of an event.
pub fn unpack(event: &[u8; 4]) -> (u8, &[u8]) {
    let n = match event[0] & 15 {
        0 | 1 => 0,
        5 | 0xf => 1,
        2 | 6 | 0xc | 0xd => 2,
        _ => 3,
    };
    (event[0] >> 4, &event[1..1 + n])
}

/// Joins the pieces of system exclusive messages, which come at most three bytes to an event.
#[derive(Default)]
pub struct Joiner {
    /// The message begun on each cable.
    begun: BTreeMap<u8, Vec<u8>>,
}

/// A longer message is passed on in parts of this size, as CoreMIDI takes at most 64 KB at once.
const PART: usize = 32 << 10;

impl Joiner {
    /// What an event's bytes complete: a whole message, or a large part of a very long one.
    pub fn join(&mut self, cable: u8, bytes: &[u8]) -> Option<Vec<u8>> {
        let first = *bytes.first()?;
        if first >= 0xf8 {
            return Some(bytes.to_vec());
        }
        if first == 0xf0 {
            self.begun.insert(cable, vec![]);
        } else if first >= 0x80 && first != 0xf7 {
            // Any other message ends one that was cut off.
            self.begun.remove(&cable);
        }
        let Some(message) = self.begun.get_mut(&cable) else {
            return (first >= 0x80 && first != 0xf7).then(|| bytes.to_vec());
        };
        message.extend(bytes);
        if bytes.last() == Some(&0xf7) {
            return self.begun.remove(&cable);
        }
        (message.len() >= PART).then(|| std::mem::take(message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn there_and_back(pieces: &[&[u8]]) -> Vec<Vec<u8>> {
        let (mut packer, mut joiner) = (Packer::default(), Joiner::default());
        let events: Vec<_> = pieces.iter().flat_map(|p| packer.pack(2, p)).collect();
        assert!(events.iter().all(|e| unpack(e).0 == 2));
        events.iter().filter_map(|e| joiner.join(2, unpack(e).1)).collect()
    }

    #[test]
    fn midi_messages_survive_the_trip() {
        let messages: [&[u8]; 9] = [&[0x90, 60, 100], &[0xf8], &[0xc3, 7], &[0xf1, 5], &[0xf2, 1, 2], &[0xf6], &[0xf0, 0xf7], &[0xf0, 1, 0xf7], &[0xf0, 1, 2, 3, 4, 0xf7]];
        assert_eq!(there_and_back(&[&messages.concat()]), messages);
        let bytes = messages.concat();
        let one_by_one: Vec<_> = bytes.chunks(1).collect();
        assert_eq!(there_and_back(&one_by_one), messages);
        assert_eq!(Packer::default().pack(0, &[0xf0, 0x7d, 0, 0xf7]), [[4, 0xf0, 0x7d, 0], [5, 0xf7, 0, 0]]);
    }

    #[test]
    fn a_long_message_in_pieces_stays_whole_around_a_clock() {
        let long: Vec<u8> = std::iter::once(0xf0).chain((0..1000).map(|n| n as u8 & 0x7f)).chain([0xf7]).collect();
        let back = there_and_back(&[&long[..256], &[0xf8], &long[256..]]);
        assert_eq!(back, [vec![0xf8], long]);
    }

    #[test]
    fn a_very_long_message_comes_in_parts() {
        let long: Vec<u8> = std::iter::once(0xf0).chain((0..100_000).map(|n| n as u8 & 0x7f)).chain([0xf7]).collect();
        let back = there_and_back(&[&long]);
        assert!(back.len() == 4 && back.concat() == long, "{} parts", back.len());
    }

    #[test]
    fn running_status_is_filled_in_and_a_cut_message_is_dropped() {
        assert_eq!(there_and_back(&[&[0x99, 36, 100, 38, 90]]), [[0x99, 36, 100], [0x99, 38, 90]]);
        assert_eq!(there_and_back(&[&[0xf0, 1, 2, 3, 0x99, 36, 100, 0xf7]]), [[0x99, 36, 100]]);
        assert!(there_and_back(&[&[1, 2, 0xf7]]).is_empty());
    }
}
