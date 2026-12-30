//! A file for whoever is to look into a problem: this Mac, and the last runs from the log. No
//! firmware, kits or sounds go into it. `tr8s boot --replay` takes it like the log itself.
use std::process::Command;

/// The run with the problem may not be the last, if the app was started again since.
const RUNS: usize = 5;

/// The report, from the log as it is now.
pub fn make() -> Result<String, String> {
    let path = crate::log::path().ok_or("There is no home folder")?;
    let log = std::fs::read(&path).map_err(|e| format!("The log can't be read: {e}"))?;
    let home = std::env::var("HOME").unwrap_or_default();
    Ok(text(&mac(), &String::from_utf8_lossy(&log), &home))
}

fn text(mac: &str, log: &str, home: &str) -> String {
    let starts: Vec<usize> = log.match_indices("RUN ").map(|m| m.0).filter(|&at| at == 0 || log.as_bytes()[at - 1] == b'\n').collect();
    let from = starts.len().checked_sub(RUNS).map_or(starts.first().copied().unwrap_or(log.len()), |n| starts[n]);
    // Files plugged into EXT IN are in the log with their folders, which may have the user's name.
    let runs = if home.len() > 1 { log[from..].replace(home, "~") } else { log[from..].into() };
    format!(
        "TR-8S Emulator problem report\n\
         What went wrong, and roughly when:\n\n\n\
         {mac}\n\
         Below are the last {} times the emulator ran: controls moved, notes received by MIDI, what the display\n\
         showed, and how the sound kept up. Times are in milliseconds since each start.\n\n{runs}",
        starts.len().min(RUNS)
    )
}

fn mac() -> String {
    let ask = |program: &str, args: &[&str]| {
        let out = Command::new(program).args(args).output().ok()?;
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    let ask = |program: &str, args: &[&str]| ask(program, args).filter(|s| !s.is_empty()).unwrap_or("unknown".into());
    let built = std::env::current_exe().and_then(|p| p.metadata()).and_then(|m| m.modified()).ok();
    let built = built.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    format!(
        "App: {} built {built}\nMac: {}, {}, {} cores\nmacOS: {}\nLoad: {}\n",
        env!("CARGO_PKG_VERSION"),
        ask("/usr/sbin/sysctl", &["-n", "hw.model"]),
        ask("/usr/sbin/sysctl", &["-n", "machdep.cpu.brand_string"]),
        ask("/usr/sbin/sysctl", &["-n", "hw.ncpu"]),
        ask("/usr/bin/sw_vers", &["-productVersion"]),
        ask("/usr/sbin/sysctl", &["-n", "vm.loadavg"]),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_has_the_last_runs_and_no_home_folder() {
        let log: String = (1..=7).map(|n| format!("RUN {n} firmware x\nAT 5:ext-in:loop:/Users/someone/Music/{n}.wav\nSCREEN 9 RUN {n}\nEND 10\n")).collect();
        let report = text(&mac(), &log, "/Users/someone");
        assert!(!report.contains("RUN 2 ") && report.contains("RUN 3 firmware"), "{report}");
        assert!(report.contains("the last 5 times") && report.contains("ext-in:loop:~/Music/7.wav") && !report.contains("someone"), "{report}");
        // As `--replay` looks for the last run.
        assert!(report[report.rfind("\nRUN ").unwrap()..].starts_with("\nRUN 7 "));
        assert!(!report.contains("unknown"), "{report}");
        assert!(text("", "", "").contains("the last 0 times"));
    }
}
