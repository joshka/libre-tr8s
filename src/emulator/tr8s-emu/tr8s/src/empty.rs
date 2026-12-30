//! An empty memory to start with: a playable drum kit, and patterns with nothing in them.
//!
//! The boot flash holds five stores, each a header with checksums and then its records. The firmware
//! refuses to go on quietly unless all five are sound, so blank flash gives an error at every start.
//! These are written from scratch. Every value here is our own choice, usually the middle of a
//! control's range; none of the kits and patterns that a TR-8S is sold with are here.
use crate::io::crc32;
use crate::machine::FLASH_SIZE;

/// Records in the kit and pattern stores.
const COUNT: usize = 128;
const KIT: usize = 0x520;
const PATTERN: usize = 0x5fb8;
const TRACKS: usize = 11;
/// The middle of a control that goes both ways, such as tune and pan.
const CENTRE: u8 = 128;

/// A 16 MB boot flash with an empty memory, and no firmware yet: `flash_for` adds that.
pub fn flash() -> Vec<u8> {
    let mut flash = vec![0xff; FLASH_SIZE];
    // The flag is one the firmware sets for these stores when it saves them.
    store(&mut flash, 0xa0_0000, b"PTN ", 1, &pattern().repeat(COUNT));
    store(&mut flash, 0xd0_0000, b"KIT ", 1, &kit().repeat(COUNT));
    // The built-in tones are in the firmware; these two are for imported samples.
    store(&mut flash, 0xd3_0000, b"TONE", 0, &[0; 0x9000]);
    store(&mut flash, 0xd4_0000, b"PCMT", 1, &[0; 0x1_0000]);
    store(&mut flash, 0xd6_0000, b"SYS ", 0, &settings());
    flash
}

fn store(flash: &mut [u8], at: usize, tag: &[u8; 4], flag: u32, data: &[u8]) {
    let words = [1, 0, data.len() as u32, crc32(data), u32::from_le_bytes(*b"STRG"), flag, u32::from_le_bytes(*tag)];
    let head: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    flash[at..at + 4].copy_from_slice(&crc32(&head).to_le_bytes());
    flash[at + 4..at + 32].copy_from_slice(&head);
    flash[at + 32..at + 32 + data.len()].copy_from_slice(data);
}

/// Puts `bytes` at an offset of a record.
fn put(record: &mut [u8], at: usize, bytes: &[u8]) {
    record[at..at + bytes.len()].copy_from_slice(bytes);
}

/// One kit with a sound on each track that needs no recording. Without a name it shows as KIT_001 and so on.
fn kit() -> Vec<u8> {
    // Bass, snare, three toms, rim, clap, closed and open hat, cymbal, and a cowbell for the ride.
    const TONES: [u16; TRACKS] = [0, 4, 6, 7, 8, 15, 17, 21, 22, 23, 25];
    let mut k = vec![0; KIT];
    k[0x10] = 100; // Level.
    // Reverb: a hall, half way up. Tracks send nothing to it until their knob is turned.
    put(&mut k, 0x44, &[2, CENTRE, CENTRE, 0, 0, 10, 10]);
    // Delay in time with the pattern, with a few repeats.
    put(&mut k, 0x6c, &[0, 1, CENTRE, CENTRE, 80, 7, 0, 13, 0, 0, 50, 1, 15, 15, CENTRE, CENTRE, CENTRE]);
    k[0xa0] = 12; // Master effect: a low-pass filter, off.
    put(&mut k, 0xb4, &[CENTRE; 25]);
    k[0xd4] = CENTRE; // EXT IN's pan.
    put(&mut k, 0xf9, &[CENTRE, 1]); // LFO rate, in time with the pattern.
    for (track, tone) in TONES.iter().enumerate() {
        let at = 0x184 + track * 0x34;
        put(&mut k, at, &tone.to_le_bytes());
        // Tune, decay, level, gain and pan; then an LFO that is on but has no depth.
        put(&mut k, at + 2, &[CENTRE, CENTRE, 255, 80, CENTRE, 0, 0, 0, 1, CENTRE]);
        put(&mut k, at + 0x1c, &[CENTRE; 24]);
        // The effect on each track is THRU.
        k[0x3c0 + track * 0x20] = 12;
    }
    k
}

/// One pattern without steps, at 120. Without a name it shows as PTN_001 and so on.
fn pattern() -> Vec<u8> {
    const LAST: u8 = 15;
    let mut p = vec![0; PATTERN];
    put(&mut p, 0x10, &1200u16.to_le_bytes());
    p[0x12] = 1; // Kit.
    p[0x13] = 2; // Scale: sixteenths.
    put(&mut p, 0x20, &[CENTRE; 13]); // Shuffle, of the pattern and each track.
    p[0x30] = 1; // Variation A.
    put(&mut p, 0x31, &[LAST; 20]); // Last step, of the variations and the tracks.
    p[0x48] = 1; // Flam spacing.
    put(&mut p, 0x4b, &std::array::from_fn::<u8, 16, _>(|step| step as u8));
    put(&mut p, 0x6c, &[4, 8, LAST, LAST]); // Fills: how often, which, and their last steps.
    // The kit stays as chosen when the pattern changes, so 0x72 is off.
    for variation in 0..10 {
        // TRIGGER OUT's track has every step on.
        for step in 0..16 {
            p[0x94 + variation * 0x984 + 11 * 0x40 + step * 4] = 80;
        }
    }
    p
}

fn settings() -> Vec<u8> {
    let mut s = vec![0; 0x2f0];
    put(&mut s, 0, &[4, 7, 2]); // LCD contrast, brightness and the glow of lights that are off. Contrast 4 shows as 5.
    s[8] = 0; // No demo.
    put(&mut s, 0xc, &1200u16.to_le_bytes());
    put(&mut s, 0x25c, &[1; 8]); // The panel plays the sounds.
    // MIDI: patterns on channel 10 and kits on 1, with the notes the owner's manual lists.
    put(&mut s, 0x2a8, &[0, 0, 9, 0]);
    put(&mut s, 0x2ac, &[36, 38, 43, 47, 50, 37, 39, 42, 46, 49, 51]);
    put(&mut s, 0x2b7, &[35, 40, 41, 45, 48, 56, 54, 44, 55, 57, 59]);
    put(&mut s, 0x2c2, &[CENTRE, 1, 1]); // No note for the trigger track; pass MIDI on.
    s[0x2cd] = 1; // Obey start and stop.
    s
}
