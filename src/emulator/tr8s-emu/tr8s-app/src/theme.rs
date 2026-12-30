//! Colours, type and the few plain controls the window is built from.
use rune::{Color, El, Family, Shape, TextStyle, Tx, canvas, col, el, hex, row, text};

#[derive(Clone, Copy)]
pub struct Ui {
    pub dark: bool,
    /// Behind everything.
    pub well: Color,
    pub chrome: Color,
    pub rule: Color,
    pub ink: Color,
    pub dim: Color,
    pub faint: Color,
    /// An unlit button.
    pub key: Color,
    pub key_edge: Color,
    pub track: Color,
    pub knob: Color,
    pub accent: Color,
    pub accent_soft: Color,
    /// Display glass and what shows on it.
    pub glass: Color,
    pub glyph: Color,
    pub glyph_off: Color,
    pub segment: Color,
    pub segment_off: Color,
}

fn c(s: &str) -> Color {
    hex(s).expect("palette literal")
}

impl Ui {
    pub fn new(dark: bool) -> Self {
        if dark {
            Ui {
                dark,
                well: c("#1b1c1e"),
                chrome: c("#27282b"),
                rule: c("#101113"),
                ink: c("#eeeff1"),
                dim: c("#a4a8af"),
                faint: c("#70757d"),
                key: c("#3a3c41"),
                key_edge: c("#17181a"),
                track: c("#111214"),
                knob: c("#4a4d53"),
                accent: c("#4d9fff"),
                accent_soft: c("#22364f"),
                glass: c("#14170a"),
                glyph: c("#d3e02c"),
                glyph_off: c("#1f240f"),
                segment: c("#ff5a3c"),
                segment_off: c("#26150f"),
            }
        } else {
            Ui {
                dark,
                well: c("#f3f4f5"),
                chrome: c("#e9eaec"),
                rule: c("#d2d4d8"),
                ink: c("#1c1d20"),
                dim: c("#5a5f67"),
                faint: c("#878c95"),
                key: c("#e6e8eb"),
                key_edge: c("#c3c7cd"),
                track: c("#d9dce0"),
                knob: c("#ffffff"),
                accent: c("#0a6cde"),
                accent_soft: c("#dbe9fb"),
                glass: c("#14170a"),
                glyph: c("#d3e02c"),
                glyph_off: c("#1f240f"),
                segment: c("#ff5a3c"),
                segment_off: c("#26150f"),
            }
        }
    }
}

pub const SYSTEM: Family = Family::Named("System Font");
const TABULAR: &str = "'tnum' 1";

pub const BODY: TextStyle = TextStyle::new(13.0, 400.0).family(SYSTEM).features(TABULAR).lh(16.0);
pub const STRONG: TextStyle = TextStyle::new(13.0, 600.0).family(SYSTEM).features(TABULAR).lh(16.0);
pub const SMALL: TextStyle = TextStyle::new(11.0, 400.0).family(SYSTEM).features(TABULAR).lh(14.0);
pub const SMALL_STRONG: TextStyle = TextStyle::new(11.0, 600.0).family(SYSTEM).features(TABULAR).lh(14.0);
pub const TITLE: TextStyle = TextStyle::new(20.0, 600.0).family(SYSTEM).lh(26.0);
pub const MONO: TextStyle = TextStyle::new(11.0, 400.0).family(Family::SystemMono).lh(14.0);

pub fn t(value: impl Into<String>, style: TextStyle, color: Color) -> El {
    text(value.into()).font(style).color(color).nowrap()
}

/// Wrapping text.
pub fn para(value: impl Into<String>, style: TextStyle, color: Color) -> El {
    text(value.into()).font(style).color(color).w_full().wrap()
}

pub fn vrule(ui: Ui) -> El {
    el().w(1.0).h_full().fill(ui.rule)
}

pub fn hrule(ui: Ui) -> El {
    el().h(1.0).w_full().fill(ui.rule)
}

/// A titled inspector section.
pub fn section(ui: Ui, title: &str, body: El) -> El {
    col().w_full().gap(8.0).child(t(title, SMALL_STRONG, ui.dim)).child(body)
}

pub fn field(ui: Ui, name: &str, value: impl Into<String>) -> El {
    row().w_full().min_h(18.0).justify_between().gap(12.0).child(t(name, SMALL, ui.dim)).child(t(value, SMALL, ui.ink))
}

pub fn button<S: 'static>(ui: Ui, name: &'static str, primary: bool, act: impl Fn(&mut S, &mut Tx) + 'static) -> El {
    el().key(name)
        .role("button")
        .label(name)
        .focusable(true)
        .h(28.0)
        .px(14.0)
        .center()
        .radius(6.0)
        .fill(if primary { ui.accent } else { ui.key })
        .border(if ui.dark || primary { 0.0 } else { 1.0 }, ui.key_edge)
        .hover_brightness(if ui.dark { 1.12 } else { 0.97 })
        .press_brightness(if ui.dark { 0.85 } else { 0.92 })
        .on_press(act)
        .child(t(name, BODY, if primary { Color::WHITE } else { ui.ink }).a11y_hidden())
}

/// A borderless toolbar button with a 16-point symbol.
pub fn icon_button<S: 'static>(ui: Ui, name: &'static str, help: &'static str, glyph: Glyph, active: bool, act: impl Fn(&mut S, &mut Tx) + 'static) -> El {
    el().key(name)
        .role("button")
        .label(name)
        .help(help)
        .focusable(true)
        .size(32.0, 28.0)
        .center()
        .radius(6.0)
        .fill(if active { ui.accent_soft } else { Color::TRANSPARENT })
        .hover_fill(ui.key)
        .on_press(act)
        .child(glyph.draw(if active { ui.accent } else { ui.ink }))
}

#[derive(Clone, Copy)]
pub enum Glyph {
    Pause,
    Play,
    Restart,
    Sidebar,
    Folder,
    Record,
    Speaker,
    Keyboard,
    Lock,
}

impl Glyph {
    pub fn draw(self, ink: Color) -> El {
        use rune::{LineCap, Path};
        let s = Shape::new();
        let shape = match self {
            Glyph::Pause => s.rounded_rect([3.5, 2.5, 3.0, 11.0], 1.0, ink).rounded_rect([9.5, 2.5, 3.0, 11.0], 1.0, ink),
            Glyph::Play => s.fill([[4.0, 2.2], [13.4, 8.0], [4.0, 13.8]], ink),
            Glyph::Restart => s
                .stroke_path(&Path::arc([8.0, 8.4], 5.2, -0.6, 4.9), 1.5, LineCap::Round, ink)
                .fill([[10.2, 5.6], [14.6, 6.2], [13.6, 1.8]], ink),
            Glyph::Sidebar => s
                .stroke_svg("M3 2.8h10a1.4 1.4 0 0 1 1.4 1.4v7.6a1.4 1.4 0 0 1-1.4 1.4H3a1.4 1.4 0 0 1-1.4-1.4V4.2A1.4 1.4 0 0 1 3 2.8z", 1.3, LineCap::Round, ink)
                .line([10.2, 3.0], [10.2, 13.0], 1.3, LineCap::Butt, ink),
            Glyph::Record => s.stroke_path(&Path::arc([8.0, 8.0], 6.0, 0.0, std::f32::consts::TAU), 1.3, LineCap::Round, ink).rounded_rect([4.7, 4.7, 6.6, 6.6], 3.3, ink),
            Glyph::Speaker => s
                .fill([[1.8, 6.0], [4.6, 6.0], [8.2, 2.9], [8.2, 13.1], [4.6, 10.0], [1.8, 10.0]], ink)
                .stroke_path(&Path::arc([8.2, 8.0], 2.8, -0.9, 0.9), 1.3, LineCap::Round, ink)
                .stroke_path(&Path::arc([8.2, 8.0], 5.6, -0.9, 0.9), 1.3, LineCap::Round, ink),
            Glyph::Keyboard => [3.6, 6.4, 9.2, 12.0]
                .into_iter()
                .fold(s.stroke_svg("M2.6 3.4h10.8a1.4 1.4 0 0 1 1.4 1.4v6.4a1.4 1.4 0 0 1-1.4 1.4H2.6a1.4 1.4 0 0 1-1.4-1.4V4.8a1.4 1.4 0 0 1 1.4-1.4z", 1.3, LineCap::Round, ink), |s, x| {
                    s.rounded_rect([x - 0.8, 5.6, 1.6, 1.6], 0.4, ink)
                })
                .line([4.6, 10.0], [11.4, 10.0], 1.4, LineCap::Round, ink),
            Glyph::Lock => s.stroke_svg("M5 7.4V5.2a3 3 0 0 1 6 0v2.2", 1.4, LineCap::Round, ink).rounded_rect([3.4, 7.2, 9.2, 6.6], 1.6, ink),
            Glyph::Folder => s.stroke_svg(
                "M1.8 12V4.2A1.2 1.2 0 0 1 3 3h3l1.5 1.7H13a1.2 1.2 0 0 1 1.2 1.2V12a1.2 1.2 0 0 1-1.2 1.2H3A1.2 1.2 0 0 1 1.8 12z",
                1.3,
                LineCap::Round,
                ink,
            ),
        };
        canvas(shape).size(16.0, 16.0).a11y_hidden()
    }
}

pub fn mix(a: Color, b: Color, f: f32) -> Color {
    let l = |x: f32, y: f32| x + (y - x) * f;
    Color { r: l(a.r, b.r), g: l(a.g, b.g), b: l(a.b, b.b), a: l(a.a, b.a) }
}
