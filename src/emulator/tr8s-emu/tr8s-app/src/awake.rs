//! Keeps the Mac from going to sleep while the TR-8S plays or records. macOS does that by itself while an
//! app has a sound output open, but not with the sound off, as when it plays other gear over MIDI. The
//! screen may still turn off.

use crate::engine::Frame;
use rune::KeepAwakeGuard;
use tr8s_emu::front;

const WHY: &str = "TR-8S Emulator is playing or recording";
/// Stopped, the START light blinks: 250 ms on, 250 ms off. Lit for longer than that, it plays.
const STEADY: u64 = 400;

pub struct Awake {
    /// What `pmset -g assertions` shows as the reason.
    why: &'static str,
    lit_since: Option<u64>,
    wanted: bool,
    hold: Option<KeepAwakeGuard>,
}

impl Default for Awake {
    fn default() -> Self {
        Awake { why: WHY, lit_since: None, wanted: false, hold: None }
    }
}

impl Awake {
    pub fn look(&mut self, frame: &Frame) {
        let wanted = self.wants(frame);
        if wanted != self.wanted {
            self.wanted = wanted;
            // If macOS refuses there is nothing to do about it.
            self.hold = wanted.then(|| KeepAwakeGuard::system(self.why).ok()).flatten();
        }
    }

    fn wants(&mut self, frame: &Frame) -> bool {
        let Some(front::Led::Rgb(_, green, _)) = front::button_led(front::START) else { unreachable!() };
        self.lit_since = (frame.leds[green as usize] > 0).then(|| self.lit_since.unwrap_or(frame.ms));
        let playing = self.lit_since.is_some_and(|since| frame.ms.saturating_sub(since) >= STEADY);
        !frame.paused && frame.fault.is_none() && (playing || frame.recording.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Command, Media, Runner};

    /// Other tests in this process play too, so this one has a name of its own.
    const TEST: &str = "TR-8S Emulator test of staying awake";

    /// Whether macOS says that it is kept awake for this test.
    fn held() -> bool {
        let out = std::process::Command::new("pmset").args(["-g", "assertions"]).output().unwrap();
        let ours = format!("pid {}(", std::process::id());
        String::from_utf8_lossy(&out.stdout).lines().any(|l| l.contains(&ours) && l.contains("PreventUserIdleSystemSleep") && l.contains(TEST))
    }

    #[test]
    fn a_blinking_start_light_is_not_playing() {
        let mut awake = Awake::default();
        let mut frame = Frame::default();
        let mut at = |ms: u64, lit: bool, paused: bool| {
            (frame.ms, frame.leds[27], frame.paused) = (ms, if lit { 128 } else { 0 }, paused);
            awake.wants(&frame)
        };
        assert!((0..3000).step_by(10).all(|ms| !at(ms, ms % 500 < 250, false)));
        assert!(!at(3000, true, false) && !at(3300, true, false) && at(3400, true, false));
        assert!(!at(3400, true, true), "paused");
        assert!(at(3410, true, false) && !at(3420, false, false));
        assert!(awake.wants(&Frame { recording: Some(0), ..Frame::default() }));
    }

    #[test]
    fn the_mac_stays_awake_only_while_it_plays() {
        let Some(image) = crate::tests::image() else { return };
        let media = Media::firmware(std::fs::read(image).unwrap()).unwrap();
        let mut r = Runner::new(&media);
        r.run_until(4500);
        let mut awake = Awake { why: TEST, ..Awake::default() };
        let mut held_after = |r: &mut Runner, press: bool| {
            if press {
                r.apply(Command::Button(front::START, true));
                r.run_until(r.ms() + 60);
                r.apply(Command::Button(front::START, false));
            }
            let end = r.ms() + 1500;
            while r.ms() < end {
                r.run_until(r.ms() + 10);
                awake.look(&r.frame());
            }
            held()
        };
        assert!(!held_after(&mut r, false), "before the start");
        assert!(held_after(&mut r, true), "playing");
        assert!(!held_after(&mut r, true), "stopped");
        assert!(held_after(&mut r, true), "playing again");
        drop(awake);
        assert!(!held(), "closed");
    }
}
