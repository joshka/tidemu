// SPDX-License-Identifier: MIT OR Apache-2.0
//! Colour, type and the few controls the window is built from.
use rune::{Color, El, Family, Shape, TextStyle, Tx, canvas, col, el, hex, row, text};

#[derive(Clone, Copy)]
pub struct Ui {
    pub dark: bool,
    /// Plotting surface.
    pub well: Color,
    /// Toolbar and the radio pane.
    pub chrome: Color,
    /// Conditions pane.
    pub pane: Color,
    pub rule: Color,
    pub grid: Color,
    pub ink: Color,
    pub dim: Color,
    pub faint: Color,
    /// Control faces: segments, keycaps, slider tracks.
    pub key: Color,
    pub key_edge: Color,
    pub track: Color,
    pub raised: Color,
    /// What the chip offered and the firmware read.
    pub read: Color,
    pub read_soft: Color,
    /// What you did.
    pub you: Color,
    pub you_soft: Color,
    pub on_you: Color,
    /// Where two runs part. Used for nothing else but faults.
    pub split: Color,
}

fn c(s: &str) -> Color {
    hex(s).expect("palette literal")
}

impl Ui {
    pub fn new(dark: bool) -> Self {
        if dark {
            Ui {
                dark,
                well: c("#17191c"),
                chrome: c("#26282c"),
                pane: c("#1f2125"),
                rule: c("#0c0d0f"),
                grid: c("#26292e"),
                ink: c("#eef0f2"),
                dim: c("#a3aab4"),
                faint: c("#6d747f"),
                key: c("#3a3d43"),
                key_edge: c("#17181b"),
                track: c("#0f1113"),
                raised: c("#565b64"),
                read: c("#5dd6c0"),
                read_soft: c("#1f3a38"),
                you: c("#6aaeff"),
                you_soft: c("#1f3350"),
                on_you: c("#071a30"),
                split: c("#ffb84d"),
            }
        } else {
            Ui {
                dark,
                well: c("#ffffff"),
                chrome: c("#eceef1"),
                pane: c("#f5f6f8"),
                rule: c("#d3d7dd"),
                grid: c("#eceff2"),
                ink: c("#1b1e23"),
                dim: c("#59616c"),
                faint: c("#8a929d"),
                key: c("#ffffff"),
                key_edge: c("#c4c9d0"),
                track: c("#dde1e6"),
                raised: c("#ffffff"),
                read: c("#00857a"),
                read_soft: c("#dcf2ee"),
                you: c("#1f6fd6"),
                you_soft: c("#deebfb"),
                on_you: c("#ffffff"),
                split: c("#b86200"),
            }
        }
    }
}

const SYSTEM: Family = Family::Named("System Font");
const TABULAR: &str = "'tnum' 1";

pub const BODY: TextStyle = TextStyle::new(13.0, 400.0).family(SYSTEM).features(TABULAR).lh(16.0);
pub const STRONG: TextStyle = TextStyle::new(13.0, 600.0).family(SYSTEM).features(TABULAR).lh(16.0);
pub const SMALL: TextStyle = TextStyle::new(11.0, 400.0).family(SYSTEM).features(TABULAR).lh(14.0);
pub const SMALL_STRONG: TextStyle = TextStyle::new(11.0, 600.0).family(SYSTEM).features(TABULAR).lh(14.0);
pub const LARGE: TextStyle = TextStyle::new(24.0, 500.0).family(SYSTEM).features(TABULAR).lh(28.0);
pub const HEADLINE: TextStyle = TextStyle::new(17.0, 600.0).family(SYSTEM).features(TABULAR).lh(21.0);
pub const MONO: TextStyle = TextStyle::new(12.0, 400.0).family(Family::SystemMono).lh(16.0);
pub const MONO_SMALL: TextStyle = TextStyle::new(11.0, 400.0).family(Family::SystemMono).lh(14.0);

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

pub fn spacer() -> El {
    el().grow(1.0)
}

/// A label on the left and a value on the right.
pub fn field(ui: Ui, name: &str, value: El) -> El {
    row().w_full().min_h(22.0).center_y().justify_between().gap(8.0).child(t(name, BODY, ui.ink)).child(value)
}

/// A titled inspector section.
pub fn section(ui: Ui, title: &str, body: El) -> El {
    col().w_full().gap(10.0).child(t(title, SMALL_STRONG, ui.dim)).child(body)
}

pub fn segmented<S: 'static, V: Copy + PartialEq + 'static>(
    ui: Ui,
    name: &'static str,
    items: &[(&'static str, V)],
    current: V,
    set: fn(&mut S, V, &mut Tx),
) -> El {
    let mut bar = row().key(name).role("radiogroup").label(name).h(26.0).padding(2.0).radius(7.0).fill(ui.track);
    for &(label, value) in items {
        let on = value == current;
        let mut item = el()
            .key(format!("{name}/{label}"))
            .role("radio")
            .label(label)
            .checked(on)
            .focusable(true)
            .h(22.0)
            .px(11.0)
            .grow(1.0)
            .center()
            .radius(5.0)
            .on_press(move |s: &mut S, tx: &mut Tx| set(s, value, tx))
            .child(t(label, if on { STRONG } else { BODY }, if on { ui.ink } else { ui.dim }).a11y_hidden());
        if on {
            item = item.fill(ui.raised).shadow(0.5, 1.5, Color::BLACK.alpha(0.18));
        }
        bar = bar.child(item);
    }
    bar
}

pub fn switch<S: 'static>(ui: Ui, name: &'static str, on: bool, toggle: fn(&mut S)) -> El {
    el().key(name)
        .role("switch")
        .label(name)
        .checked(on)
        .focusable(true)
        .size(34.0, 20.0)
        .radius(10.0)
        .fill(if on { ui.you } else { ui.raised })
        .border(if ui.dark || on { 0.0 } else { 1.0 }, ui.key_edge)
        .on_press(toggle)
        .child(
            el().key("knob")
                .size(16.0, 16.0)
                .radius(8.0)
                .fill(Color::WHITE)
                .shadow(0.5, 2.0, Color::BLACK.alpha(0.3))
                .absolute(if on { 16.0 } else { 2.0 }, 2.0)
                .motion(rune::tok::motion::SNAPPY),
        )
}

/// A slider over `min..=max`, snapping to `step`.
pub fn slider<S: 'static>(
    ui: Ui,
    name: &'static str,
    value: f64,
    range: (f64, f64),
    step: f64,
    enabled: bool,
    set: fn(&mut S, f64),
) -> El {
    let (min, max) = range;
    let fraction = ((value - min) / (max - min)).clamp(0.0, 1.0) as f32;
    let snap = move |v: f64| ((v / step).round() * step).clamp(min, max);
    let fill = if enabled { ui.you } else { ui.faint };
    let knob = if ui.dark { ui.ink } else { Color::WHITE };
    let track = ui.track;
    let edge = Color::BLACK.alpha(if ui.dark { 0.45 } else { 0.28 });
    rune::canvas_with(move |[w, h], _| {
        let y = h / 2.0;
        let x = 8.0 + (w - 16.0) * fraction;
        Shape::new()
            .rounded_rect([0.0, y - 2.0, w, 4.0], 2.0, track)
            .rounded_rect([0.0, y - 2.0, x, 4.0], 2.0, fill)
            .rounded_rect([x - 8.5, y - 8.0, 17.0, 17.0], 8.5, edge)
            .rounded_rect([x - 8.0, y - 8.0, 16.0, 16.0], 8.0, knob)
    })
    .key(name)
    .role("slider")
    .label(name)
    .range_value(value, min, max)
    .focusable(true)
    .w_full()
    .h(22.0)
    .on_key(move |s: &mut S, event, _| {
        let by = match event.key {
            rune::Key::Left => -step,
            rune::Key::Right => step,
            _ => return false,
        };
        set(s, snap(value + by));
        true
    })
    .on_drag(move |s: &mut S, drag, _| {
        if drag.phase != rune::Phase::Up {
            let f = f64::from((drag.x - 8.0) / (drag.w - 16.0)).clamp(0.0, 1.0);
            set(s, snap(min + f * (max - min)));
        }
    })
}

pub fn button<S: 'static>(ui: Ui, name: &'static str, act: impl Fn(&mut S, &mut Tx) + 'static) -> El {
    el().key(name)
        .role("button")
        .label(name)
        .focusable(true)
        .h(26.0)
        .px(12.0)
        .center()
        .radius(6.0)
        .fill(ui.key)
        .border(if ui.dark { 0.0 } else { 1.0 }, ui.key_edge)
        .hover_brightness(if ui.dark { 1.12 } else { 0.97 })
        .press_brightness(if ui.dark { 0.85 } else { 0.92 })
        .on_press(act)
        .child(t(name, BODY, ui.ink).a11y_hidden())
}

/// A borderless toolbar button showing a 16 × 16 glyph.
pub fn icon_button<S: 'static>(
    ui: Ui,
    name: &'static str,
    glyph: Glyph,
    active: bool,
    act: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    el().key(name)
        .role("button")
        .label(name)
        .help(name)
        .focusable(true)
        .size(32.0, 28.0)
        .center()
        .radius(6.0)
        .fill(if active { ui.you_soft } else { Color::TRANSPARENT })
        .hover_fill(ui.key)
        .on_press(act)
        .child(glyph.draw(if active { ui.you } else { ui.ink }))
}

#[derive(Clone, Copy)]
pub enum Glyph {
    Pause,
    Play,
    Power,
    Camera,
    Chevron,
}

impl Glyph {
    pub fn draw(self, ink: Color) -> El {
        use rune::{LineCap, Path};
        let s = Shape::new();
        let shape = match self {
            Glyph::Pause => s.rounded_rect([3.5, 2.5, 3.0, 11.0], 1.0, ink).rounded_rect([9.5, 2.5, 3.0, 11.0], 1.0, ink),
            Glyph::Play => s.fill([[4.0, 2.2], [13.4, 8.0], [4.0, 13.8]], ink),
            Glyph::Power => s
                .stroke_path(&Path::arc([8.0, 8.6], 5.3, -0.95, 4.09), 1.5, LineCap::Round, ink)
                .line([8.0, 1.8], [8.0, 7.6], 1.5, LineCap::Round, ink),
            Glyph::Camera => s
                .stroke_svg(
                    "M2.8 4.6h2.3l1-1.6h3.8l1 1.6h2.3a1.2 1.2 0 0 1 1.2 1.2v6a1.2 1.2 0 0 1-1.2 1.2H2.8a1.2 1.2 0 0 1-1.2-1.2v-6a1.2 1.2 0 0 1 1.2-1.2z",
                    1.3,
                    LineCap::Round,
                    ink,
                )
                .stroke_path(&Path::arc([8.0, 8.7], 2.3, 0.0, std::f32::consts::TAU), 1.3, LineCap::Round, ink),
            Glyph::Chevron => s.stroke([[4.5, 6.5], [8.0, 10.0], [11.5, 6.5]], 1.5, ink),
        };
        canvas(shape).size(16.0, 16.0).a11y_hidden()
    }
}

/// A cell of fixed width in a table row.
pub fn cell(width: f32, child: El) -> El {
    row().w(width).center_y().child(child)
}
