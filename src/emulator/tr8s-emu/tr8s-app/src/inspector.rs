//! Diagnostics: what the run is made of, what it sends, and what nobody has explained yet.
use crate::App;
use crate::engine::{Details, Frame, bytes};
use crate::theme::*;
use rune::{Color, El, col, el, row};
use tr8s_emu::dsp::Dspm;
use tr8s_emu::io::triggers::JACKS;

pub const WIDTH: f32 = 296.0;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Run,
    Midi,
    Core1,
    Registers,
}

const TABS: [(Tab, &str); 4] = [(Tab::Run, "Run"), (Tab::Midi, "MIDI"), (Tab::Core1, "Core 1"), (Tab::Registers, "Registers")];

/// Where each part of the machine comes from. Kept in step with the README.
const PARTS: &[(&str, &[&str])] = &[
    ("Run by the firmware", &["Both Cortex-M4 cores", "Screens, lights and menus", "Kits, patterns and sequencer", "MIDI messages, in and out, over USB too", "Messages between the cores"]),
    ("Modelled hardware", &["LCD and light controllers", "Serial, DMA, timers, CRC", "USB, with a simulated computer that plays and records sound", "Boot flash and sample flash", "SD card slot and card", "DSP envelopes and events", "Panel processor", "Pulses on the trigger outputs", "The six sound DSPs", "DSPM, a seventh DSP the firmware leaves idle", "Delay memory for the reverb and delay", "The player for recordings, as far as your sample dump goes"]),
    ("Made up", &["Stand-ins for recordings your sample dump lacks, not Roland's sounds"]),
];

pub fn view(app: &App, frame: &Frame, details: &Details, ui: Ui, height: f32) -> El {
    let mut tabs = row().key("inspector-tabs").role("tablist").label("Inspector").w_full().h(26.0).padding(2.0).radius(7.0).fill(ui.track);
    for (tab, name) in TABS {
        let on = tab == app.tab;
        let mut item = el()
            .key(format!("tab-{name}"))
            .role("tab")
            .label(name)
            .checked(on)
            .focusable(true)
            .h(22.0)
            .grow(1.0)
            .center()
            .radius(5.0)
            .on_press(move |s: &mut App| s.tab = tab)
            .child(t(name, if on { SMALL_STRONG } else { SMALL }, if on { ui.ink } else { ui.dim }).a11y_hidden());
        if on {
            item = item.fill(ui.knob).shadow(0.5, 1.5, Color::BLACK.alpha(0.18));
        }
        tabs = tabs.child(item);
    }
    let body = match app.tab {
        Tab::Run => run(app, frame, details, ui),
        Tab::Midi => midi(details, ui),
        Tab::Core1 => console(details, ui),
        Tab::Registers => registers(details, ui),
    };
    col()
        .key("inspector")
        .w(WIDTH)
        .h(height)
        .fill(ui.chrome)
        .child(el().w_full().padding(12.0).child(tabs))
        .child(col().key(format!("inspector-body-{}", app.tab as u8)).w_full().grow(1.0).flex_basis(0.0).min_h(0.0).px(14.0).pb(14.0).gap(18.0).scroll(rune::ScrollSpec::default()).child(body))
}

fn level(peak: f32) -> String {
    if peak < 0.001 { "Silent".into() } else { format!("{:.0} dB", 20.0 * peak.log10()) }
}

fn run(app: &App, frame: &Frame, details: &Details, ui: Ui) -> El {
    let Some(run) = &app.run else { return el() };
    let media = &run.media;
    let memory = |loaded: bool| if loaded { "Copy of your dump" } else { "Empty" };
    let status = col()
        .w_full()
        .gap(2.0)
        .child(field(ui, "App", crate::VERSION))
        .child(field(ui, "Firmware", if media.known { "v3.00, checksum matches" } else { "Unknown version" }))
        .child(field(ui, "Kits and patterns", memory(media.flash.is_some())))
        .child(field(ui, "Samples", memory(media.nor.is_some())))
        .child(field(ui, "SD card", app.slot.as_ref().map_or("None".into(), |s| s.about())))
        .child(field(ui, "Read from cards", bytes(details.card_blocks[0] * 512)))
        .child(field(ui, "Written to cards", bytes(details.card_blocks[1] * 512)))
        .child(field(ui, "Device time", format!("{:.1} s", frame.ms as f64 / 1000.0)))
        .child(field(ui, "Speed", if frame.paused { "Paused".into() } else if frame.speed == 0.0 { "Measuring".into() } else { format!("{:.0}%", frame.speed * 100.0) }))
        .child(field(ui, "Sound quality", frame.quality.map_or("Sound is off".into(), |q| format!("{:.0}%", q * 100.0))))
        .child(field(ui, "Sound kept ready", details.sound.map_or("None".into(), |s| format!("{:.0} ms", s.0))))
        .child(field(ui, "Gaps in the sound", details.sound.map_or("None".into(), |s| s.1.to_string())))
        .children(details.beside.iter().map(|b| field(ui, "This Mac, beside USB", b.clone())))
        .child(field(ui, "EXT IN", app.plug.as_ref().map_or("Nothing plugged in".into(), |p| p.about())))
        .child(field(ui, "EXT IN level", level(details.ext_in)))
        .children(details.from_mac.map(|peak| field(ui, "From Mac programs, over USB", level(peak))))
        .child(field(ui, "Recordings started", details.recordings[0].to_string()))
        .child(field(ui, "Played as stand-ins", details.recordings[1].to_string()))
        .child(field(ui, "Silent, not in the dump", details.recordings[2].to_string()))
        .child(field(ui, "Memory blocks changed", details.saved_blocks.to_string()))
        .child(field(ui, "Your changes", details.keeping.clone()));
    let mut all = col()
        .w_full()
        .gap(18.0)
        .child(section(ui, "This run", status))
        .child(section(
            ui,
            "Processors",
            col()
                .w_full()
                .gap(2.0)
                .child(field(ui, "Core 0", details.cores[0].clone()))
                .child(field(ui, "Core 1", details.cores[1].clone()))
                .child(field(ui, "DSPM, the seventh DSP", match details.dspm {
                    Dspm { tasks: 1.., .. } => format!("{} tasks not carried out", details.dspm.tasks),
                    Dspm { busy: true, .. } => "Has a program we don't run".into(),
                    Dspm { on: true, .. } => "Idle, no tasks".into(),
                    _ => "Off".into(),
                })),
        ));
    for (title, parts) in PARTS {
        all = all.child(section(ui, title, col().w_full().gap(3.0).children(parts.iter().map(|p| para(*p, SMALL, ui.ink)))));
    }
    all
}

fn midi(details: &Details, ui: Ui) -> El {
    let recent = details.midi.iter().rev().take(80).map(|(ms, line)| {
        row()
            .w_full()
            .gap(10.0)
            .child(t(format!("{:.2}", *ms as f64 / 1000.0), MONO, ui.faint))
            .child(t(line.clone(), SMALL, ui.ink))
    });
    let list = if details.midi.is_empty() { para("Nothing sent yet. Press START.", SMALL, ui.dim) } else { col().w_full().gap(3.0).children(recent) };
    col()
        .w_full()
        .gap(18.0)
        .child(section(
            ui,
            "MIDI out",
            col().w_full().gap(2.0).child(field(ui, "Notes", details.notes.to_string())).child(field(ui, "Clocks", details.midi_clocks.to_string())),
        ))
        .child(section(
            ui,
            "MIDI in",
            col().w_full().gap(2.0).child(field(ui, "Port", details.midi_port.clone())).child(field(ui, "Bytes", details.midi_received.to_string())),
        ))
        .child(section(ui, "Trigger pulses", triggers(details, ui)))
        .child(section(ui, "Sent, latest first", list))
        .child(section(
            ui,
            "USB",
            col().w_full().gap(2.0).child(field(ui, "Computer sees", details.usb.clone())).children(details.usb_ports.iter().map(|p| field(ui, "Mac port", p.clone()))).child(field(ui, "MIDI events sent", details.usb_events.to_string())).child(field(ui, "Bytes received", details.usb_received.to_string())),
        ))
}

fn triggers(details: &Details, ui: Ui) -> El {
    // The device's clock: 180 MHz.
    const PER_MS: f64 = 180_000.0;
    let used = JACKS.iter().zip(&details.triggers).filter_map(|(jack, (count, last))| {
        let last = (*last)?;
        Some(field(ui, jack, format!("{count}, last {:.1} ms at {:.2} s", last.length as f64 / PER_MS, last.start as f64 / PER_MS / 1000.0)))
    });
    let none = details.triggers.iter().all(|t| t.0 == 0);
    if none { para("None yet. An ASSIGN OUT set to TRIGGER needs sound on.", SMALL, ui.dim) } else { col().w_full().gap(2.0).children(used) }
}

fn console(details: &Details, ui: Ui) -> El {
    section(
        ui,
        "What core 1 prints for its developers",
        col().w_full().gap(1.0).children(details.console.iter().map(|l| para(l.clone(), MONO, ui.ink))),
    )
}

fn registers(details: &Details, ui: Ui) -> El {
    let head = para(
        format!("The firmware used {} hardware registers that have no model. They store what is written and nothing else.", details.unmodelled.len()),
        SMALL,
        ui.dim,
    );
    let line = |a: String, r: String, w: String, v: String, ink: Color| {
        row()
            .w_full()
            .justify_between()
            .child(t(a, MONO, ink))
            .child(el().w(44.0).child(t(r, MONO, ink)))
            .child(el().w(44.0).child(t(w, MONO, ink)))
            .child(t(v, MONO, ink))
    };
    let rows = details.unmodelled.iter().take(400).map(|&(a, r, w, v)| line(format!("{a:08X}"), r.to_string(), w.to_string(), format!("{v:08X}"), ui.ink));
    section(
        ui,
        "Registers without a model",
        col().w_full().gap(2.0).child(head).child(el().h(4.0)).child(line("Address ".into(), "Reads".into(), "Writes".into(), "Last    ".into(), ui.dim)).children(rows),
    )
}
