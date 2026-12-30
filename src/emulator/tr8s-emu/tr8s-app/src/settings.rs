//! The Settings window: what the app remembers for the next start. Each choice is a file in the app's folder
//! that is there while the choice isn't the usual one.

use crate::theme::*;
use crate::{App, usb_device};
use rune::{Color, ColorScheme, Cx, El, Key, KeyEvent, SharedWindowSpec, Tx, WindowOptions, col, el, row};

pub const LABELS_OFF: &str = "key labels off";
pub const USB_SOUND: &str = "sound to USB";
pub const ALSO: &str = "sound here too";
pub const START_SILENT: &str = "start without sound";
pub const START_USB: &str = "start with USB";
pub const NO_STAND_INS: &str = "no stand-in samples";
const LIGHT: &str = "light window";
const DARK: &str = "dark window";

const WINDOW: &str = "settings";
const SIZE: (f32, f32) = (560.0, 640.0);

/// What the Settings window shows and nothing else keeps.
#[derive(Default)]
pub struct Settings {
    open: bool,
    pub scheme: ColorScheme,
    pub start_silent: bool,
    pub start_usb: bool,
    /// Whether the USB audio device was there when the window opened. Asking takes too long for every frame.
    usb_device: bool,
}

impl App {
    /// Takes up what was remembered.
    pub fn read_settings(&mut self) {
        self.labels = !self.remembers(LABELS_OFF);
        self.usb_sound = self.remembers(USB_SOUND);
        self.also = self.remembers(ALSO);
        self.stand_ins = !self.remembers(NO_STAND_INS);
        self.settings.start_silent = self.remembers(START_SILENT);
        self.settings.start_usb = self.remembers(START_USB);
        self.sound = !self.settings.start_silent;
        self.usb = self.settings.start_usb || self.usb_sound;
        self.settings.scheme = match () {
            _ if self.remembers(DARK) => ColorScheme::Dark,
            _ if self.remembers(LIGHT) => ColorScheme::Light,
            _ => ColorScheme::System,
        };
    }

    pub fn open_settings(&mut self, tx: &mut Tx) {
        if self.settings.open {
            return tx.focus_window(WINDOW);
        }
        self.settings.open = true;
        tx.open_shared_window(self.settings_window());
    }

    pub fn settings_window(&mut self) -> SharedWindowSpec<App> {
        self.settings.usb_device = usb_device::installed();
        let mut options = WindowOptions::default();
        options.resizable = false;
        SharedWindowSpec::new(WINDOW, "Settings", SIZE, view)
            .options(options)
            .fit_content_height()
            .centered()
            .on_key(key_down)
            .on_open_failed(|s: &mut App, why, _| s.say(format!("Couldn't open Settings: {why}")))
            .on_close(|s: &mut App, _| s.settings.open = false)
    }

    fn set_scheme(&mut self, scheme: ColorScheme) {
        self.settings.scheme = scheme;
        self.remember(LIGHT, scheme == ColorScheme::Light);
        self.remember(DARK, scheme == ColorScheme::Dark);
        self.apply_scheme();
    }

    /// For the parts of the windows that macOS draws.
    pub fn apply_scheme(&self) {
        if let Some(handle) = self.handle.get() {
            handle.set_color_scheme(self.settings.scheme);
        }
    }

    pub fn dark(&self, system: bool) -> bool {
        match (std::env::var("TR8S_APPEARANCE").as_deref(), self.settings.scheme) {
            (Ok("dark"), _) => true,
            (Ok("light"), _) => false,
            (_, ColorScheme::Dark) => true,
            (_, ColorScheme::Light) => false,
            (_, ColorScheme::System) => system,
        }
    }

    fn set_start_silent(&mut self, on: bool) {
        self.settings.start_silent = on;
        self.remember(START_SILENT, on);
    }

    fn set_start_usb(&mut self, on: bool) {
        self.settings.start_usb = on;
        self.remember(START_USB, on);
    }

    /// The firmware lists its recordings only as it starts, so this waits for the next restart: one now would
    /// lose what isn't stored.
    pub fn set_stand_ins(&mut self, on: bool) {
        self.stand_ins = on;
        self.remember(NO_STAND_INS, !on);
    }
}

fn key_down(_: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let close = event.key == Key::Escape;
    if close {
        tx.close_window();
    }
    close
}

fn view(app: &App, cx: &mut Cx<App>) -> El {
    let ui = Ui::new(app.dark(cx.system_dark()));
    let s = &app.settings;
    let scheme = |name, scheme| (name, s.scheme == scheme, scheme);
    let to_usb = app.usb_sound;
    let usb_note = if s.usb_device {
        "The USB audio device has a channel for each drum, for recording in a music program."
    } else {
        "To send it to a music program, install the USB audio device first: run “make install” in the emulator's usb-device folder."
    };
    let folder = match &app.folder {
        Some(_) => "What you store with WRITE, imported samples and these settings.",
        None => "Saving is off (--no-save), so these settings last until you quit.",
    };
    let mut kept = vec![line(ui, "Kits and patterns", folder, None)];
    if app.folder.is_some() {
        kept = vec![line(ui, "Kits and patterns", folder, Some(button(ui, "Show in Finder", false, |s: &mut App, tx| s.show_folder(tx))))];
    }
    col()
        .w_full()
        .px(20.0)
        .py(20.0)
        .gap(20.0)
        .fill(ui.well)
        .child(group(ui, "Window", vec![
            line(ui, "Appearance", "", Some(choice(
                ui,
                "Appearance",
                true,
                [scheme("System", ColorScheme::System), scheme("Light", ColorScheme::Light), scheme("Dark", ColorScheme::Dark)],
                App::set_scheme,
            ))),
            switch(ui, "Show keys on the panel", "A yellow label on every control, as with ⌘K.", app.labels, true, |s, _| s.toggle_labels()),
        ]))
        .child(group(ui, "Sound", vec![
            switch(ui, "Play sound when the app starts", "The loudspeaker button turns it on and off at any time.", !s.start_silent, true, |s, on| s.set_start_silent(!on)),
            line(ui, "Play through", usb_note, Some(choice(
                ui,
                "Play through",
                s.usb_device || to_usb,
                [("This Mac", !to_usb, false), ("USB", to_usb, true)],
                App::send_sound_to_usb,
            ))),
            switch(ui, "Also play on this Mac", "While sound goes to USB.", app.also, to_usb, |s, _| s.toggle_also()),
            switch(
                ui,
                "Stand-in samples",
                "Made-up sounds for recordings that your sample dump lacks. A change takes effect when the TR-8S restarts.",
                app.stand_ins,
                true,
                App::set_stand_ins,
            ),
        ]))
        .child(group(ui, "USB", vec![switch(
            ui,
            "Connect USB when the app starts",
            if to_usb { "Always so while sound goes to USB." } else { "For MIDI over USB with other Mac programs." },
            s.start_usb || to_usb,
            !to_usb,
            App::set_start_usb,
        )]))
        .child(group(ui, "Saved on this Mac", kept))
}

fn group(ui: Ui, title: &str, lines: Vec<El>) -> El {
    let mut card = col().w_full().radius(8.0).fill(ui.chrome).border(1.0, ui.rule);
    for (n, line) in lines.into_iter().enumerate() {
        if n > 0 {
            card = card.child(el().w_full().px(14.0).child(hrule(ui)));
        }
        card = card.child(line);
    }
    col().w_full().gap(8.0).child(t(title, STRONG, ui.ink)).child(card)
}

fn line(ui: Ui, name: &str, about: &str, control: Option<El>) -> El {
    let mut words = col().grow(1.0).flex_basis(0.0).min_w(0.0).gap(2.0).child(t(name, BODY, ui.ink));
    if !about.is_empty() {
        words = words.child(para(about, SMALL, ui.dim));
    }
    row().w_full().min_h(44.0).px(14.0).py(9.0).gap(20.0).center_y().child(words).children(control)
}

/// A line that turns something on or off, wherever it is clicked.
fn switch(ui: Ui, name: &'static str, about: &str, on: bool, enabled: bool, set: impl Fn(&mut App, bool) + 'static) -> El {
    let knob = el().absolute(if on { 18.0 } else { 2.0 }, 2.0).size(18.0, 18.0).radius(9.0).fill(Color::WHITE);
    let track = el().size(38.0, 22.0).radius(11.0).fill(if on { ui.accent } else { ui.key_edge }).child(knob).a11y_hidden();
    let line = line(ui, name, about, Some(track)).key(name).role("switch").label(name).checked(on);
    if enabled { line.focusable(true).on_press(move |s: &mut App| set(s, !on)) } else { line.disabled(true).opacity(0.45) }
}

/// One of a few, side by side.
fn choice<T: Copy + 'static, const N: usize>(ui: Ui, name: &'static str, enabled: bool, options: [(&'static str, bool, T); N], set: fn(&mut App, T)) -> El {
    let group = row().key(name).role("radiogroup").label(name).px(2.0).py(2.0).gap(2.0).radius(7.0).fill(ui.track);
    let group = group.children(options.into_iter().map(|(title, chosen, value)| {
        let part = el()
            .key(title)
            .role("radio")
            .label(title)
            .checked(chosen)
            .h(24.0)
            .px(12.0)
            .center()
            .radius(5.0)
            .fill(if chosen { ui.knob } else { Color::TRANSPARENT })
            .child(t(title, BODY, ui.ink).a11y_hidden());
        if enabled { part.focusable(true).on_press(move |s: &mut App| set(s, value)) } else { part.disabled(true) }
    }));
    if enabled { group } else { group.opacity(0.45) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::To;

    #[test]
    fn settings_are_there_at_the_next_start() {
        let dir = std::env::temp_dir().join(format!("tr8s-app-settings-{}", std::process::id()));
        let start = || {
            let mut app = App::new();
            app.folder = Some(dir.clone());
            app.read_settings();
            app
        };
        let mut app = start();
        assert!(app.labels && app.sound && app.stand_ins && !app.usb && !app.also);
        assert_eq!(app.settings.scheme, ColorScheme::System);
        app.set_scheme(ColorScheme::Light);
        app.set_scheme(ColorScheme::Dark);
        app.toggle_labels();
        app.set_start_silent(true);
        app.set_start_usb(true);
        app.set_stand_ins(false);
        assert!(app.sound && !app.usb, "only the next start is different");

        let mut app = start();
        assert!(!app.labels && !app.sound && !app.stand_ins && app.usb && !app.usb_sound);
        assert!(app.dark(false));
        app.set_scheme(ColorScheme::System);
        app.set_start_silent(false);
        app.set_start_usb(false);
        app.set_stand_ins(true);
        app.toggle_labels();
        app.send_sound_to_usb(true);
        app.toggle_also();

        let app = start();
        assert!(app.labels && app.sound && app.stand_ins && app.also);
        assert!(app.usb && app.output() == Some(To::Usb), "sound to USB needs the cable");
        assert_eq!(app.settings.scheme, ColorScheme::System);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn choosing_where_sound_goes_does_not_turn_it_on() {
        let mut app = App::new();
        app.toggle_sound();
        app.send_sound_to_usb(true);
        assert!(app.usb && app.usb_sound && app.output().is_none());
        app.send_sound_to_usb(false);
        assert!(!app.usb_sound && app.output().is_none());
        // The menu's item does, as it says "Play".
        app.toggle_usb_sound();
        assert_eq!(app.output(), Some(To::Usb));
    }
}
