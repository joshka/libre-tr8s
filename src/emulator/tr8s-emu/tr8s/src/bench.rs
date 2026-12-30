//! `tr8s bench`: what the emulator costs, in the steps the app takes and without a loudspeaker.
//!
//! Three machines do the same things: one with its DSPs off, so that the difference is theirs, one with
//! everything on one thread and one as the app runs it.

use std::time::{Duration, Instant};
use tr8s_emu::dsp::SAMPLE_HZ;
use tr8s_emu::front;
use tr8s_emu::machine::Machine;

/// When the firmware has started and shows a kit.
const READY: u64 = 4700;
/// The share of the time the app spends at most; see `LOAD` in tr8s-app.
const LOAD: f64 = 0.75;

/// What this process has used so far: processor seconds and cycles, on all its threads.
#[cfg(target_os = "macos")]
fn used() -> (f64, f64) {
    unsafe extern "C" {
        fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut u64) -> i32;
        fn clock_gettime_nsec_np(clock: u32) -> u64;
    }
    // rusage_info_v4: 16 bytes of UUID, then 64-bit words, of which these are ri_instructions and ri_cycles.
    let mut info = [0u64; 64];
    let cycles = unsafe { proc_pid_rusage(std::process::id() as i32, 4, info.as_mut_ptr()) == 0 }.then_some(info[32]);
    // CLOCK_PROCESS_CPUTIME_ID
    (unsafe { clock_gettime_nsec_np(12) } as f64 / 1e9, cycles.unwrap_or(0) as f64)
}

#[cfg(not(target_os = "macos"))]
fn used() -> (f64, f64) {
    (0.0, 0.0)
}

struct Part {
    ms: u64,
    /// Without the rests.
    wall: Duration,
    used: (f64, f64),
    /// Every step's time, in order of length.
    steps: Vec<Duration>,
}

/// Runs a while. At the device's own speed the thread rests as the app's does, also when it is late: macOS
/// takes the priority away from urgent threads that never rest, for seconds.
fn part(m: &mut Machine, ms: u64, paced: bool) -> Part {
    let (begun, before) = (Instant::now(), used());
    let mut due = begun;
    let mut steps: Vec<_> = (0..ms)
        .map(|i| {
            if paced {
                let rest = if i % 10 == 0 { Duration::from_micros(200) } else { Duration::ZERO };
                std::thread::sleep(due.saturating_duration_since(Instant::now()).max(rest));
                due = due.max(Instant::now()) + Duration::from_millis(1);
            }
            let start = Instant::now();
            m.run_ms(1);
            m.run_dsps();
            start.elapsed()
        })
        .collect();
    let (wall, after) = (steps.iter().sum(), used());
    steps.sort();
    Part { ms, wall, used: (after.0 - before.0, after.1 - before.1), steps }
}

impl Part {
    fn show(&self, name: &str, dsps: bool) {
        let made = self.ms as f64 / 1000.0;
        let load = self.wall.as_secs_f64() / made;
        let at = |share: f64| self.steps[((self.steps.len() - 1) as f64 * share) as usize].as_secs_f64() * 1000.0;
        print!(
            "{name:<26} {:>6.1}% {:>6.1}% {:>7.2} {:>7.2} {:>7.2}",
            100.0 * load, 100.0 * self.used.0 / made, self.used.1 / made / 1e9, at(0.5), at(0.99)
        );
        println!("{}", if dsps { format!(" {:>7.0}%", 100.0 * (LOAD / load).min(1.0)) } else { String::new() });
    }
}

fn tap(m: &mut Machine, button: u8) {
    m.button(button, true);
    part(m, 50, true);
    m.button(button, false);
    part(m, 300, true);
}

/// `patterns` are numbered from 0, 16 to a bank.
pub fn run(new: impl Fn() -> Machine + Sync, patterns: &[u8], ms: u64) {
    let load = std::process::Command::new("sysctl").args(["-n", "vm.loadavg"]).output().ok();
    println!("The Mac's load: {}", load.map_or("unknown".into(), |o| String::from_utf8_lossy(&o.stdout).trim().to_string()));
    println!("{:<26} {:>7} {:>7} {:>7} {:>7} {:>7} {:>8}", "", "time", "CPU", "Gcycles", "ms/step", "slow 1%", "quality");
    for (name, dsps, crew) in [("Without the DSPs", false, false), ("Live, one thread", true, false), ("Live, three threads", true, true)] {
        println!("{name}");
        // A thread of its own, as in the app, whose priority ends with it.
        std::thread::scope(|s| s.spawn(|| measure(new(), dsps, crew, patterns, ms)).join().unwrap());
    }
}

fn measure(mut m: Machine, dsps: bool, crew: bool, patterns: &[u8], ms: u64) {
    m.bus.io.dsp.set_crew(crew.then_some(tr8s_emu::urgent));
    part(&mut m, READY, false).show("  starting, DSPs off", false);
    tr8s_emu::urgent();
    m.bus.io.dsp.set_live(true);
    m.bus.io.dsp.audio.on = dsps;
    part(&mut m, 200, true);
    part(&mut m, ms, true).show("  stopped", dsps);
    for &step in patterns {
        choose(&mut m, step, true);
        tap(&mut m, front::START);
        let audio = &mut m.bus.io.dsp.audio;
        audio.out.clear();
        let before: Vec<_> = audio.cores.iter().map(|c| (c.executed, c.interpreted)).collect();
        let playing = part(&mut m, ms, true);
        playing.show(&format!("  playing {}", name(step)), dsps);
        let audio = &m.bus.io.dsp.audio;
        if dsps {
            let samples = (ms * SAMPLE_HZ / 1000) as f64;
            let each: Vec<_> = audio.cores.iter().zip(before).map(|(c, b)| ((c.executed - b.0) as f64 / samples, (c.interpreted - b.1) as f64 / samples)).collect();
            // The sound must not depend on how it was made: this number is the same on every run.
            let sum = audio.out.iter().flatten().fold(0u64, |s, v| (s ^ v.to_bits() as u64).wrapping_mul(0x100_0000_01b3));
            let list = |f: fn(&(f64, f64)) -> f64| each.iter().map(|e| format!("{:.0}", f(e))).collect::<Vec<_>>().join(" ");
            println!("    instructions a sample {}, interpreted {}; sound {sum:016x}", list(|e| e.0), list(|e| e.1));
        }
        tap(&mut m, front::START);
        for c in &m.bus.io.dsp.audio.cores {
            assert!(c.fault.is_none(), "{:?}", c.fault);
        }
    }
}

/// A pattern as the device numbers it.
fn name(pattern: u8) -> String {
    format!("{}-{:02}", pattern / 16 + 1, pattern % 16 + 1)
}

/// Goes to a pattern, first to its bank, which holding PTN SELECT asks for.
fn choose(m: &mut Machine, pattern: u8, paced: bool) {
    let mut press = |button: u8, down: bool, ms: u64| {
        m.button(button, down);
        part(m, ms, paced);
    };
    press(front::PTN_SELECT, true, 600);
    press(front::STEP + pattern / 16, true, 50);
    press(front::STEP + pattern / 16, false, 100);
    press(front::PTN_SELECT, false, 300);
    press(front::STEP + pattern % 16, true, 50);
    press(front::STEP + pattern % 16, false, 500);
}

/// Processor time of this thread alone, in milliseconds.
#[cfg(target_os = "macos")]
fn spent() -> f64 {
    unsafe extern "C" {
        fn clock_gettime_nsec_np(clock: u32) -> u64;
    }
    // CLOCK_THREAD_CPUTIME_ID
    unsafe { clock_gettime_nsec_np(16) as f64 / 1e6 }
}

#[cfg(not(target_os = "macos"))]
fn spent() -> f64 {
    0.0
}

/// Plays all 128 patterns for `ms` each and lists what they need, the most first. It runs four at a time and
/// as fast as it can, so only the instructions are exact: `run` times the ones that stand out.
pub fn scan(new: impl Fn() -> Machine + Sync, ms: u64) {
    let next = std::sync::atomic::AtomicU8::new(0);
    let found = std::sync::Mutex::new(vec![]);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| loop {
                let bank = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if bank >= 8 {
                    return;
                }
                let mut m = new();
                m.run_ms(READY);
                m.bus.io.dsp.set_live(true);
                m.bus.io.dsp.audio.on = true;
                for pattern in bank * 16..bank * 16 + 16 {
                    choose(&mut m, pattern, false);
                    let shown = [m.bus.io.lcd.row(0), m.bus.io.lcd.row(1)].map(|r| r.to_vec());
                    m.button(front::START, true);
                    m.run_ms(50);
                    m.button(front::START, false);
                    m.run_dsps();
                    let count = |m: &Machine| m.bus.io.dsp.audio.cores.iter().map(|c| [c.executed, c.interpreted]).collect::<Vec<_>>();
                    let (before, from) = (count(&m), m.bus.io.dsp.audio.at);
                    let mut steps: Vec<f64> = (0..ms)
                        .map(|_| {
                            let start = spent();
                            m.run_ms(1);
                            m.run_dsps();
                            spent() - start
                        })
                        .collect();
                    let samples = (m.bus.io.dsp.audio.at - from) as f64;
                    let each: Vec<[f64; 2]> = count(&m).iter().zip(&before).map(|(a, b)| [0, 1].map(|i| (a[i] - b[i]) as f64 / samples)).collect();
                    let load = steps.iter().sum::<f64>() / ms as f64;
                    steps.sort_by(f64::total_cmp);
                    let slow = steps[steps.len() * 99 / 100];
                    let fault = m.bus.io.dsp.audio.cores.iter().find_map(|c| c.fault.clone());
                    found.lock().unwrap().push((pattern, each, load, slow, shown, fault));
                    m.button(front::START, true);
                    m.run_ms(50);
                    m.button(front::START, false);
                    m.run_ms(200);
                    m.bus.io.dsp.audio.out.clear();
                }
            });
        }
    });
    let mut found = found.into_inner().unwrap();
    let all = |each: &[[f64; 2]], i: usize| each.iter().map(|e| e[i]).sum::<f64>();
    found.sort_by(|a, b| all(&b.1, 0).total_cmp(&all(&a.1, 0)));
    println!("pattern  instructions a sample, each DSP's   interpreted    CPU  slow 1%  screen");
    for (pattern, each, load, slow, shown, fault) in &found {
        let list = each.iter().map(|e| format!("{:3.0}", e[0])).collect::<Vec<_>>().join(" ");
        let text = String::from_utf8_lossy(&shown[1]).trim().to_string();
        println!("{}  {:5.0}  {list}  {:5.1} {:>5.0}% {slow:>6.2}  {:02x?} {text} {}", name(*pattern), all(each, 0), all(each, 1), load * 100.0, &shown[0][10..], fault.clone().unwrap_or_default());
    }
}

/// Times kit changes while a pattern plays, as the app runs them. Each step is counted against what it may take, 10 ms
/// at a time, so that a slow millisecond the app makes up for at once doesn't count.
pub fn kits(new: impl Fn() -> Machine + Sync, times: usize) {
    println!("{:<8} {:>12} {:>12} {:>12} {:>18}", "", "over, ms", "worst 10 ms", "quality", "sound");
    let mut over: Vec<f64> = vec![];
    for run in 1..=times {
        let (late, worst, sum) = std::thread::scope(|s| s.spawn(|| change_kits(new())).join().unwrap());
        println!("run {run:<4} {:>12.1} {:>11.0}% {:>11.0}% {sum:>18x}", late, worst * 100.0, 100.0 * (LOAD / worst).min(1.0));
        over.push(late);
    }
    over.sort_by(f64::total_cmp);
    println!("Over its time for each kit change: median {:.1} ms, from {:.1} to {:.1}", over[times / 2], over[0], over[times - 1]);
}

/// The milliseconds of sound made too slowly for each of 8 changes, the load of the worst 10 ms, and a sum of the sound.
fn change_kits(mut m: Machine) -> (f64, f64, u64) {
    m.bus.io.dsp.set_crew(Some(tr8s_emu::urgent));
    part(&mut m, READY, false);
    tr8s_emu::urgent();
    m.bus.io.dsp.set_live(true);
    m.bus.io.dsp.audio.on = true;
    tap(&mut m, front::KIT);
    tap(&mut m, front::START);
    part(&mut m, 1000, true);
    m.bus.io.dsp.audio.out.clear();
    let (mut late, mut worst) = (0, 0.0f64);
    for _ in 0..8 {
        m.encoder(0, 1);
        for _ in 0..50 {
            let load = part(&mut m, 10, true).wall.as_secs_f64() * 100.0;
            late += (load > LOAD) as u32;
            worst = worst.max(load);
        }
    }
    let sum = m.bus.io.dsp.audio.out.iter().flatten().fold(0u64, |s, v| (s ^ v.to_bits() as u64).wrapping_mul(0x100_0000_01b3));
    (late as f64 * 10.0 / 8.0, worst, sum)
}
