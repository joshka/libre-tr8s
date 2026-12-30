//! The loudspeakers beside USB. The USB device sets the pace and the loudspeakers have a clock of their
//! own, so their copy of the mix is played faster or slower by some millionths to keep up with it.
use super::{MS, Ring, speakers};
use rune::media::AudioOutput;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};
use tr8s_emu::dsp::SAMPLE_HZ;

/// Samples kept ready, against uneven steps and the two devices' differing turns.
const KEEP: i64 = 20 * MS as i64;
/// Seconds in which half or so of an error is made good, and the most the speed changes: far more than
/// clocks differ by, and less than can be heard.
const EASE: f64 = 4.0;
const MOST: f64 = 0.002;

type Opened = (Arc<Ring>, AudioOutput);

/// Opens the loudspeakers and keeps them going. That happens on other threads, as USB can't wait for it.
pub struct Beside {
    opening: Option<Receiver<Result<Opened, String>>>,
    open: Option<Opened>,
    follow: Follow,
    /// How much was played when it last changed, and when that was.
    played: (u64, Instant),
    /// When to try again.
    retry: Instant,
    pub failure: Option<String>,
}

impl Beside {
    pub fn new() -> Beside {
        Beside { opening: None, open: None, follow: Follow::default(), played: (0, Instant::now()), retry: Instant::now(), failure: None }
    }

    pub fn put(&mut self, sound: &[[f32; 2]]) {
        self.attend();
        if let Some((ring, _)) = &self.open {
            self.follow.put(sound, ring);
        }
    }

    pub fn rest(&self, on: bool) {
        if let Some((ring, _)) = &self.open {
            ring.resting.store(on, Relaxed);
        }
    }

    pub fn playing(&self) -> bool {
        self.open.is_some()
    }

    fn attend(&mut self) {
        let now = Instant::now();
        if let Some((ring, _)) = &self.open {
            let played = ring.played.load(Relaxed);
            if played != self.played.0 {
                self.played = (played, now);
            } else if now - self.played.1 > Duration::from_millis(500) {
                // Another output was chosen, or this one unplugged. Take the one there is now.
                self.close();
                self.retry = now;
            }
        } else if let Some(opening) = &self.opening {
            match opening.try_recv() {
                Ok(Ok(open)) => {
                    (self.open, self.opening, self.failure) = (Some(open), None, None);
                    (self.follow, self.played) = (Follow::default(), (0, now));
                }
                Err(TryRecvError::Empty) => {}
                failed => {
                    self.opening = None;
                    self.failure = Some(if let Ok(Err(why)) = failed { why } else { "stopped".into() });
                    self.retry = now + Duration::from_secs(2);
                }
            }
        } else if now >= self.retry {
            let (to, from) = channel();
            std::thread::spawn(move || drop(to.send(speakers())));
            self.opening = Some(from);
        }
    }

    fn close(&mut self) {
        if let Some(open) = self.open.take() {
            std::thread::spawn(move || drop(open));
        }
    }
}

impl Drop for Beside {
    fn drop(&mut self) {
        self.close();
    }
}

/// Fits sound made by one clock to a ring emptied by another.
#[derive(Default)]
struct Follow {
    /// The last four samples in. Sound comes out between the middle two, this far along.
    last: [[f32; 2]; 4],
    at: f64,
    /// Samples too many in the ring, evened out over about a second.
    over: f64,
    started: bool,
    level: f32,
    out: Vec<[f32; 2]>,
}

impl Follow {
    fn put(&mut self, sound: &[[f32; 2]], ring: &Ring) {
        let ready = ring.ready();
        if !self.started || !(0..=4 * KEEP).contains(&ready) {
            // Begin, or begin again after a hold-up too long to make good by speed.
            ring.made.store(ring.played.load(Relaxed), Relaxed);
            ring.put(&[[0.0; 2]; KEEP as usize]);
            (self.started, self.over, self.level) = (true, 0.0, 0.0);
        }
        let step = 1.0 + (self.over / (EASE * SAMPLE_HZ as f64)).clamp(-MOST, MOST);
        self.out.clear();
        for &s in sound {
            // From silence within a millisecond, as it may begin anywhere in a wave.
            self.level = (self.level + 1.0 / MS as f32).min(1.0);
            self.last = [self.last[1], self.last[2], self.last[3], s.map(|v| v * self.level)];
            while self.at < 1.0 {
                self.out.push(std::array::from_fn(|c| between(self.last.map(|s| s[c]), self.at as f32)));
                self.at += step;
            }
            self.at -= 1.0;
        }
        ring.put(&self.out);
        let share = (sound.len() as f64 / SAMPLE_HZ as f64).min(1.0);
        self.over += ((ring.ready() - KEEP) as f64 - self.over) * share;
    }
}

/// A smooth curve through the middle two of four samples (Catmull-Rom).
fn between([a, b, c, d]: [f32; 4], at: f32) -> f32 {
    b + 0.5 * at * (c - a + at * (2.0 * a - 5.0 * b + 4.0 * c - d + at * (3.0 * (b - c) + d - a)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::Playing;

    /// Seconds of a tone made a millisecond at a time and played 512 samples at a time, by a clock that is
    /// fast by `off`.
    fn play(seconds: usize, off: f64, hold_up: bool) -> (Vec<f32>, Arc<Ring>, Follow) {
        let ring = Arc::new(Ring::new(2));
        let (mut follow, mut playing) = (Follow::default(), Playing::new(ring.clone(), true));
        let (mut all, mut out, mut clock) = (vec![], vec![0.0; 1024], 0.0);
        for ms in 0..1000 * seconds {
            let made: Vec<_> = (96 * ms..96 * (ms + 1)).map(|n| [(n as f64 * 200.0 / 96_000.0 * std::f64::consts::TAU).sin() as f32 * 0.5; 2]).collect();
            if !(hold_up && (4000..4100).contains(&ms)) {
                follow.put(&made, &ring);
            }
            clock += 96.0 * (1.0 + off);
            while clock >= 512.0 {
                playing.render(&mut out);
                all.extend(out.iter().step_by(2));
                clock -= 512.0;
            }
        }
        (all, ring, follow)
    }

    #[test]
    fn differing_clocks_leave_no_gaps_or_clicks() {
        for off in [0.0, 100e-6, -100e-6, 1e-3, -1e-3] {
            let (all, ring, follow) = play(60, off, false);
            assert_eq!(ring.missed.load(Relaxed), 0, "{off}");
            // Without correction, the largest would be off by 5760 samples by now.
            assert!((follow.over - -off * EASE * 96_000.0).abs() < 60.0, "{off}: {}", follow.over);
            // A 200 Hz tone at half level moves by 0.0066 a sample at most, once it has faded in.
            let jump = all[9600..].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
            assert!(jump < 0.0068, "{off}: {jump}");
            let end = &all[all.len() - 9600..];
            assert!((end.iter().fold(0.0f32, |m, v| m.max(v.abs())) - 0.5).abs() < 1e-3);
        }
    }

    #[test]
    fn a_hold_up_is_not_made_up_for_later() {
        let (all, ring, follow) = play(10, 0.0, true);
        assert!(ring.missed.load(Relaxed) > 0);
        assert!(follow.over.abs() < 100.0, "{}", follow.over);
        let jump = all.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(jump < 0.02, "{jump}");
    }
}
