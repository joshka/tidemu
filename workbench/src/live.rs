// SPDX-License-Identifier: MIT OR Apache-2.0
//! The running radio: controls on the left, its trace in the middle, its conditions on the right.
use crate::theme::*;
use crate::trace::{Trace, dbm, meaning, register_name, rssi_dbm};
use crate::{App, LEFT, RIGHT};
use tidemu::assumptions::{Assumption, Evidence, assumption};
use tidemu::chip::bk4819::Settle;
use tidemu::ui::{Action, RadioKey};
use rune::{Color, Cx, El, ImageFilter, LineCap, Phase, Shape, StrokeStyle, canvas, col, el, row};

const GUTTER: f32 = 148.0;
const VALUES: f32 = 92.0;
const AXIS: f32 = 24.0;
const ROW: f32 = 22.0;
/// Longer than this between reads and the plot claims nothing.
const UNSEEN: f64 = 0.75;
const DB_LABELS: [f64; 3] = [-60.0, -90.0, -120.0];
const DB: (f64, f64) = (-130.0, -40.0);

/// What part of the record the trace shows.
pub struct Scope {
    pub span: f64,
    /// Right edge while held; None follows the radio.
    pub held: Option<f64>,
    /// Pointer position across the trace, 0 to 1, so it stays put while the trace scrolls.
    pub hover: Option<f64>,
    pub shown: std::cell::RefCell<Vec<u8>>,
}

impl Default for Scope {
    fn default() -> Self {
        Scope { span: 8.0, held: None, hover: None, shown: Default::default() }
    }
}

pub fn view(app: &App, ui: Ui, cx: &Cx<App>, height: f32) -> El {
    let width = cx.window_width() - LEFT - RIGHT - 2.0;
    row()
        .w_full()
        .h(height)
        .child(radio(app, ui))
        .child(vrule(ui))
        .child(instrument(app, ui, width, height))
        .child(vrule(ui))
        .child(conditions(app, ui))
}

// ---- The radio -------------------------------------------------------------------------------

fn keycap(app: &App, ui: Ui, key: RadioKey) -> El {
    let label = match key {
        RadioKey::PttA => "PTT A",
        RadioKey::PttB => "PTT B",
        RadioKey::Light => "Light",
        RadioKey::Menu => "Menu",
        RadioKey::Exit => "Exit",
        other => other.label(),
    };
    let down = app.pressed.contains_key(&key);
    let digit = label.len() == 1;
    let face = match key {
        RadioKey::Up | RadioKey::Down => {
            let ink = if down { ui.on_you } else { ui.ink };
            let points = if key == RadioKey::Up { [[1.0, 8.0], [6.0, 2.0], [11.0, 8.0]] } else { [[1.0, 2.0], [6.0, 8.0], [11.0, 2.0]] };
            canvas(Shape::new().fill(points, ink)).size(12.0, 10.0)
        }
        _ => t(label, if digit { HEADLINE } else { BODY }, if down { ui.on_you } else { ui.ink }),
    };
    el().key(key.name())
        .role("button")
        .label(label)
        .h(32.0)
        .grow(1.0)
        .flex_basis(0.0)
        .center()
        .radius(6.0)
        .fill(if down { ui.you } else { ui.key })
        .border(if ui.dark { 0.0 } else { 1.0 }, ui.key_edge)
        .shadow(1.0, 0.0, ui.key_edge)
        .hover_brightness(if ui.dark { 1.1 } else { 0.98 })
        .on_drag(move |s: &mut App, drag, _| match drag.phase {
            Phase::Down => s.press(key),
            Phase::Up => s.release(key),
            Phase::Move => {}
        })
        .child(face.a11y_hidden())
}

fn radio(app: &App, ui: Ui) -> El {
    use RadioKey::*;
    let mut pad = col().w_full().gap(6.0);
    for keys in [
        &[Menu, Up, Down, Exit][..],
        &[D1, D2, D3],
        &[D4, D5, D6],
        &[D7, D8, D9],
        &[Star, D0, Hash],
        &[PttA, PttB, Light],
    ] {
        if keys[0] == D1 || keys[0] == PttA {
            pad = pad.child(el().h(4.0));
        }
        pad = pad.child(row().w_full().gap(6.0).children(keys.iter().map(|&k| keycap(app, ui, k))));
    }
    let mut lines = col().w_full().gap(5.0);
    if let Some(session) = &app.session {
        let status = session.status();
        for pair in status.functions.chunks(2) {
            lines = lines.child(row().w_full().children(pair.iter().map(|&(name, on)| {
                let dot = el().size(7.0, 7.0).radius(3.5).fill(if on { ui.read } else { Color::TRANSPARENT }).border(1.0, if on { ui.read } else { ui.faint });
                row()
                    .w(128.0)
                    .center_y()
                    .gap(7.0)
                    .role("status")
                    .label(format!("{name} {}", if on { "on" } else { "off" }))
                    .child(dot)
                    .child(t(name, SMALL, if on { ui.ink } else { ui.dim }).a11y_hidden())
            })));
        }
    }
    col()
        .w(LEFT)
        .h_full()
        .padding(20.0)
        .gap(16.0)
        .fill(ui.chrome)
        .clip_soft(0.0)
        .child(lcd(&app.lcd))
        .child(pad)
        .child(section(ui, "Output lines", lines))
}

pub fn lcd(pixels: &rune::Pixels) -> El {
    el().size(256.0, 256.0).fill(Color::BLACK).pixels(pixels).image_filter(ImageFilter::Nearest).label("Radio display")
}

// ---- The trace -------------------------------------------------------------------------------

struct Lane {
    name: String,
    detail: &'static str,
    height: f32,
    value: String,
    ink: Color,
}

fn grid_step(span: f64) -> f64 {
    [0.05, 0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0].into_iter().find(|s| span / s <= 6.0).unwrap_or(20.0)
}

/// The registers with their own lane: the busiest in view, holding on to the ones already shown.
fn busiest(trace: &Trace, scope: &Scope, from: f64, to: f64, count: usize) -> Vec<u8> {
    let mut tally = [0u32; 256];
    for a in trace.between(from, to) {
        tally[a.reg as usize] += 2;
    }
    tally[0x67] = 0; // drawn with the RSSI plot
    let mut shown = scope.shown.borrow_mut();
    let mut order: Vec<u8> = (0..=127u8).filter(|&r| tally[r as usize] > 0).collect();
    order.sort_by_key(|r| {
        let n = tally[*r as usize];
        (std::cmp::Reverse(if shown.contains(r) { n * 2 } else { n }), *r)
    });
    order.truncate(count);
    order.sort_unstable();
    shown.clone_from(&order);
    order
}

fn instrument(app: &App, ui: Ui, width: f32, height: f32) -> El {
    let trace = app.trace.borrow();
    let scope = &app.scope;
    let end = scope.held.unwrap_or(trace.now);
    let start = end - scope.span;
    let plot = (width - GUTTER - VALUES).max(80.0);
    let x = move |time: f64| ((time - start) / scope.span) as f32 * plot;
    let hover = scope.hover.map(|f| (start + f * scope.span).max(0.0));
    let at = hover.map_or(end, |h| h.min(trace.now));
    let level = trace.level_at(at).copied();
    let read = trace.last_read(0x67, at).copied();

    // Header.
    let mhz = level.map_or("—".into(), |l| format!("{:.5}", l.hz as f64 / 1e6));
    let header = row()
        .w_full()
        .h(64.0)
        .px(16.0)
        .center_y()
        .gap(20.0)
        .child(
            row().items_baseline().gap(6.0).child(t(mhz, LARGE, ui.ink)).child(t("MHz", BODY, ui.dim)),
        )
        .child(match level {
            Some(crate::trace::Level { stuck_hz: Some(hz), .. }) => t(format!("Still receiving {:.5}", hz as f64 / 1e6), STRONG, ui.split),
            Some(l) => t(
                format!("{} · {}", if l.squelch { "Squelch open" } else { "Squelch closed" }, if l.audio { "audio on" } else { "silent" }),
                BODY,
                ui.dim,
            ),
            None => el(),
        })
        .child(spacer())
        .child(if scope.held.is_some() {
            button(ui, "Follow Live", |s: &mut App, _| s.scope.held = None)
        } else {
            el()
        })
        .child(segmented(ui, "Time span", &[("2 s", 2.0), ("8 s", 8.0), ("30 s", 30.0)], scope.span, |s: &mut App, v, _| s.scope.span = v));

    // Lanes.
    let table_rows = (((height - 64.0 - 2.0 - 392.0 - 38.0 - 24.0) / ROW).floor()).max(3.0) as usize;
    let regs = busiest(&trace, scope, start, end, 5);
    let keys_now: Vec<_> = trace.keys.iter().filter(|k| k.down <= at && k.up.is_none_or(|up| up >= at)).map(|k| k.label).collect();
    let on = |b: bool, yes: &str, no: &str| if b { yes.to_string() } else { no.to_string() };
    let ink = |b: bool| if b { ui.ink } else { ui.dim };
    let mut lanes = vec![
        Lane { name: "Keys".into(), detail: "", height: 28.0, value: keys_now.join(" "), ink: ui.you },
        Lane { name: "Tuned".into(), detail: "", height: 48.0, value: level.map_or(String::new(), |l| format!("{:.4}", l.hz as f64 / 1e6)), ink: ui.ink },
        Lane {
            name: "RSSI".into(),
            detail: "",
            height: 104.0,
            value: read.map_or(String::new(), |a| dbm(rssi_dbm(a.value))),
            ink: ui.read,
        },
        Lane { name: "Squelch".into(), detail: "", height: 24.0, value: level.map_or(String::new(), |l| on(l.squelch, "Open", "Closed")), ink: ink(level.is_some_and(|l| l.squelch)) },
        Lane { name: "Speaker".into(), detail: "", height: 24.0, value: level.map_or(String::new(), |l| on(l.audio, "On", "Off")), ink: ink(level.is_some_and(|l| l.audio)) },
        Lane { name: "LCD writes".into(), detail: "", height: 28.0, value: String::new(), ink: ui.dim },
    ];
    for &reg in &regs {
        let last = trace.changes.iter().rev().find(|c| c.reg == reg && c.t <= at);
        lanes.push(Lane {
            name: format!("{reg:02X}"),
            detail: register_name(reg),
            height: 22.0,
            value: last.map_or(String::new(), |c| format!("{:04X}", c.value)),
            ink: if last.is_some_and(|c| c.read) { ui.read } else { ui.ink },
        });
    }
    let used: f32 = lanes.iter().map(|l| l.height).sum();
    let trace_h = 392.0;

    let mut s = Shape::new();
    let bottom = AXIS + used.max(trace_h - AXIS);
    let mut labels: Vec<El> = Vec::new();

    // Time ruler.
    let step = grid_step(scope.span);
    let mut tick = (start / step).ceil() * step;
    while tick <= end {
        if tick >= 0.0 {
            let px = x(tick).round();
            s = s.rect([px, AXIS, 1.0, bottom - AXIS], ui.grid);
            if px > 14.0 && px < plot - 26.0 {
                let digits = if step < 0.1 { 2 } else if step < 1.0 { 1 } else { 0 };
                labels.push(el().absolute(px - 30.0, 5.0).w(60.0).center().child(t(format!("{tick:.digits$} s"), SMALL, ui.faint)));
            }
        }
        tick += step;
    }
    // Before power-on there is nothing to show.
    if start < 0.0 {
        s = s.rect([0.0, AXIS, x(0.0).max(0.0), bottom - AXIS], ui.pane);
    }

    let mut y = AXIS;
    for (index, lane) in lanes.iter().enumerate() {
        let (top, h) = (y, lane.height);
        s = s.rect([0.0, top + h - 1.0, plot, 1.0], ui.grid);
        match index {
            0 => {
                for key in &trace.keys {
                    let (a, b) = (x(key.down).max(0.0), x(key.up.unwrap_or(trace.now)).min(plot));
                    if b <= 0.0 || a >= plot {
                        continue;
                    }
                    s = s.rounded_rect([a, top + 6.0, (b - a).max(3.0), h - 13.0], 3.0, ui.you);
                    if b + 40.0 < plot {
                        labels.push(el().absolute(b.max(a + 3.0) + 5.0, top + 6.0).child(t(key.label, SMALL, ui.you)));
                    }
                }
            }
            1 => {
                // A step per retune, labelled where there is room to read it.
                let first = trace.levels.partition_point(|l| l.t < start).saturating_sub(1);
                let mut runs: Vec<(f64, u64)> = Vec::new();
                for l in trace.levels.range(first.min(trace.levels.len())..).take_while(|l| l.t <= end) {
                    if runs.last().is_none_or(|r| r.1 != l.hz) {
                        runs.push((l.t, l.hz));
                    }
                }
                // Height is frequency within the range in view, so a sweep draws a ramp.
                let tuned = || runs.iter().map(|r| r.1).filter(|hz| *hz > 0);
                let (low, high) = (tuned().min().unwrap_or(0), tuned().max().unwrap_or(0));
                let level = |hz: u64| {
                    let f = if high > low { (hz - low) as f32 / (high - low) as f32 } else { 0.0 };
                    top + h - 8.0 - f * (h - 16.0)
                };
                let mut path: Vec<[f32; 2]> = Vec::new();
                let mut free = 0.0;
                for (i, &(from, hz)) in runs.iter().enumerate().filter(|(_, r)| r.1 > 0) {
                    let a = x(from).max(0.0);
                    let b = runs.get(i + 1).map_or(x(end.min(trace.now)), |n| x(n.0)).min(plot);
                    let py = level(hz);
                    path.extend([[a, py], [b, py]]);
                    if b - a > 62.0 && a >= free {
                        let dy = if py > top + h / 2.0 { -17.0 } else { 3.0 };
                        labels.push(el().absolute(a + 6.0, py + dy).child(t(format!("{:.4}", hz as f64 / 1e6), SMALL, ui.dim)));
                        free = a + 62.0;
                    }
                }
                if path.len() > 1 {
                    s = s.stroke(path, 1.5, ui.dim);
                }
            }
            2 => s = rssi_plot(s, &trace, ui, [start, end], [top, h, plot], &x),
            3 | 4 => {
                let pick = |l: &crate::trace::Level| if index == 3 { l.squelch } else { l.audio };
                s = digital(s, &trace, [start, end.min(trace.now)], [top, h, plot], &x, pick, ui);
            }
            5 => {
                let mut bins = vec![0u32; plot.ceil() as usize + 1];
                for &(time, pixels) in &trace.lcd {
                    if time >= start && time <= end {
                        bins[(x(time).max(0.0) as usize).min(plot as usize)] += pixels;
                    }
                }
                let per_frame = 16384.0 * scope.span as f32 / plot / 0.05;
                for (i, &n) in bins.iter().enumerate().filter(|(_, n)| **n > 0) {
                    let bar = ((n as f32 / per_frame).sqrt() * (h - 8.0)).clamp(2.0, h - 8.0);
                    s = s.rect([i as f32, top + h - 3.0 - bar, 1.0, bar], ui.dim);
                }
            }
            _ => {
                let reg = regs[index - 6];
                let mid = top + (h / 2.0).floor();
                s = s.rect([0.0, mid, plot, 1.0], ui.grid);
                // One bar per point of width: reads above the line, writes below.
                let mut last = [-1.0f32; 2];
                for a in trace.between(start, end).filter(|a| a.reg == reg) {
                    let px = x(a.t).floor();
                    if last[a.read as usize] == px {
                        continue;
                    }
                    last[a.read as usize] = px;
                    s = if a.read { s.rect([px, mid - 7.0, 1.0, 7.0], ui.read) } else { s.rect([px, mid + 1.0, 1.0, 7.0], ui.ink) };
                }
            }
        }
        y += h;
    }

    // Cursor.
    if let Some(hover) = hover {
        let px = x(hover).clamp(0.0, plot - 1.0).round();
        s = s.rect([px, AXIS - 4.0, 1.0, bottom - AXIS + 4.0], ui.ink);
        let since = trace.tunes.iter().rev().find(|tune| **tune <= hover).map(|tune| hover - tune);
        let mut caption = format!("{hover:.3} s");
        if let Some(since) = since.filter(|s| *s < 1.0) {
            caption += &format!(", {:.1} ms after retune", since * 1e3);
        }
        let wide = caption.len() as f32 * 6.2 + 14.0;
        labels.push(
            el().absolute((px - wide / 2.0).clamp(0.0, plot - wide), 2.0).w(wide).h(18.0).center().radius(4.0).fill(ui.ink).child(t(caption, SMALL_STRONG, ui.well)),
        );
    }

    let mut names = col().w(GUTTER).pt(AXIS);
    let mut values = col().w(VALUES).pt(AXIS);
    for lane in &lanes {
        let scale = DB_LABELS.iter().filter(|_| lane.name == "RSSI").map(|&db| {
            row().absolute(GUTTER - 50.0, db_offset(db, lane.height) - 7.0).w(42.0).justify_end().child(t(format!("{db:.0}").replace('-', "−"), SMALL, ui.faint))
        });
        names = names.child(
            row().w_full().h(lane.height).pl(16.0).gap(6.0).center_y().child(if lane.detail.is_empty() && lane.name.len() > 2 {
                t(lane.name.clone(), BODY, ui.dim)
            } else {
                row().w_full().gap(6.0).center_y().child(t(lane.name.clone(), MONO_SMALL, ui.ink)).child(t(lane.detail, SMALL, ui.dim))
            }).children(scale),
        );
        let style = if lane.name.len() == 2 { MONO } else { BODY };
        values = values.child(row().w_full().h(lane.height).pl(12.0).center_y().child(t(lane.value.clone(), style, lane.ink)));
    }
    let surface = el()
        .key("trace")
        .role("group")
        .label("Signal trace")
        .size(plot, trace_h)
        .clip_soft(0.0)
        .child(canvas(s).absolute(0.0, 0.0).size(plot, trace_h))
        .children(labels)
        .on_pointer_move_local(|s: &mut App, p, _| {
            s.scope.hover = Some(f64::from(p.x / p.w).clamp(0.0, 1.0));
        })
        .on_hover_change(|s: &mut App, over, _| {
            if !over {
                s.scope.hover = None;
            }
        })
        .on_press(|s: &mut App| s.scope.held = if s.scope.held.is_some() { None } else { Some(s.view_end()) })
        .on_wheel(|s: &mut App, w, _| {
            let seconds = f64::from(w.dx) / 500.0 * s.scope.span;
            if seconds == 0.0 {
                return false;
            }
            s.pan(-seconds);
            true
        })
        .on_magnify(|s: &mut App, m, _| {
            s.scope.span = (s.scope.span / f64::from(1.0 + m.delta)).clamp(0.2, 60.0);
            true
        });

    col()
        .w(width)
        .h_full()
        .fill(ui.well)
        .child(header)
        .child(hrule(ui))
        .child(row().w_full().h(trace_h).child(names).child(surface).child(values))
        .child(hrule(ui))
        .child(if app.assuming { assumptions(app, ui, table_rows + 1) } else { changes(&trace, ui, start, end, hover, table_rows) })
}

fn db_offset(db: f64, h: f32) -> f32 {
    8.0 + ((DB.1 - db.clamp(DB.0, DB.1)) / (DB.1 - DB.0)) as f32 * (h - 16.0)
}

/// Level the model offers (line), what you inject (dashes) and what the firmware read (dots).
fn rssi_plot(mut s: Shape, trace: &Trace, ui: Ui, [start, end]: [f64; 2], [top, h, plot]: [f32; 3], x: &dyn Fn(f64) -> f32) -> Shape {
    let y = |db: f64| top + db_offset(db, h);
    for db in DB_LABELS {
        s = s.rect([0.0, y(db).round(), plot, 1.0], ui.grid);
    }
    let first = trace.levels.partition_point(|l| l.t < start).saturating_sub(1);
    let stop = end.min(trace.now);
    let shown: Vec<_> = trace.levels.range(first.min(trace.levels.len())..).take_while(|l| l.t <= end).collect();
    let mut dashes: Vec<Vec<[f32; 2]>> = Vec::new();
    for (i, l) in shown.iter().enumerate() {
        let a = x(l.t).max(0.0);
        let b = shown.get(i + 1).map_or(x(stop), |n| x(n.t));
        if let Some(db) = l.injected {
            let py = y(db);
            match dashes.last_mut() {
                Some(run) if run.last().is_some_and(|p| (p[0] - a).abs() < 0.5) => run.extend([[a, py], [b, py]]),
                _ => dashes.push(vec![[a, py], [b, py]]),
            }
        }
    }
    let style = StrokeStyle::new().with_cap(LineCap::Butt).with_dash_array([5.0, 4.0]);
    for run in dashes {
        s = s.stroke_styled(run, false, 1.5, style.clone(), ui.you);
    }
    // Reads: hold each value until the next, but leave a gap where the firmware stopped looking.
    let mut runs: Vec<Vec<[f32; 2]>> = Vec::new();
    let mut dots: Vec<[f32; 2]> = Vec::new();
    let mut before = f64::MIN;
    for a in trace.between(start - 0.5, end).filter(|a| a.reg == 0x67 && a.read) {
        let p = [x(a.t), y(rssi_dbm(a.value))];
        if a.t - before > UNSEEN {
            runs.push(Vec::new());
        }
        before = a.t;
        let line = runs.last_mut().unwrap();
        if let Some(&[_, py]) = line.last() {
            if (py - p[1]).abs() < 0.25 && line.len() > 1 && line[line.len() - 2][1] == py {
                line.last_mut().unwrap()[0] = p[0];
            } else {
                line.push([p[0], py]);
                if (py - p[1]).abs() >= 0.25 {
                    line.push(p);
                }
            }
        } else {
            line.push(p);
        }
        if dots.last().is_none_or(|d| p[0] - d[0] >= 5.0) {
            dots.push(p);
        }
    }
    let floor = top + h - 1.0;
    for line in runs.into_iter().filter(|l| l.len() > 1) {
        for pair in line.windows(2).filter(|w| w[1][0] - w[0][0] > 0.01) {
            s = s.rect([pair[0][0], pair[0][1], pair[1][0] - pair[0][0], (floor - pair[0][1]).max(0.0)], ui.read_soft);
        }
        s = s.stroke(line, 1.5, ui.read);
    }
    for [px, py] in dots {
        s = s.rounded_rect([px - 1.75, py - 1.75, 3.5, 3.5], 1.75, ui.read);
    }
    s
}

fn digital(mut s: Shape, trace: &Trace, [start, end]: [f64; 2], [top, h, plot]: [f32; 3], x: &dyn Fn(f64) -> f32, pick: impl Fn(&crate::trace::Level) -> bool, ui: Ui) -> Shape {
    let (hi, lo) = (top + 6.5, top + h - 6.5);
    let first = trace.levels.partition_point(|l| l.t < start).saturating_sub(1);
    let mut line: Vec<[f32; 2]> = Vec::new();
    let mut last = None;
    for l in trace.levels.range(first.min(trace.levels.len())..).take_while(|l| l.t <= end) {
        let state = pick(l);
        if last == Some(state) {
            continue;
        }
        let px = x(l.t).max(0.0);
        if let Some(p) = line.last().copied() {
            line.push([px, p[1]]);
        }
        line.push([px, if state { hi } else { lo }]);
        last = Some(state);
    }
    if let Some(p) = line.last().copied() {
        line.push([x(end).min(plot), p[1]]);
        for pair in line.windows(2).filter(|w| w[0][1] == hi && w[1][1] == hi) {
            s = s.rect([pair[0][0], hi, pair[1][0] - pair[0][0], lo - hi], ui.read_soft);
        }
        s = s.stroke(line, 1.5, if last == Some(true) { ui.read } else { ui.faint });
    }
    s
}

fn changes(trace: &Trace, ui: Ui, start: f64, end: f64, hover: Option<f64>, rows: usize) -> El {
    let upto = trace.changes.partition_point(|c| c.t <= hover.unwrap_or(end));
    let selected = hover.and(upto.checked_sub(1));
    // Keep the row under the cursor in the middle, and the newest at the bottom otherwise.
    let last = if hover.is_some() { (upto + rows / 2).min(trace.changes.len()).max(rows.min(trace.changes.len())) } else { upto };
    let first = last.saturating_sub(rows);
    let in_view = trace.between(start, end).count();
    let head = |name: &str| t(name, SMALL, ui.faint);
    let mut list = col()
        .w_full()
        .child(
            row()
                .w_full()
                .h(38.0)
                .px(16.0)
                .center_y()
                .justify_between()
                .child(sheets(ui, false))
                .child(t(format!("{in_view} accesses in view"), SMALL, ui.dim)),
        )
        .child(line(ui, [head("Time"), head("Register"), head("From"), head("To"), head("Meaning"), head("Then repeated")], false).h(20.0));
    for (i, c) in trace.changes.iter().enumerate().take(last).skip(first) {
        let tone = if c.read { ui.read } else { ui.ink };
        list = list.child(line(
            ui,
            [
                t(format!("{:.4}", c.t), MONO, ui.dim),
                row()
                    .gap(8.0)
                    .center_y()
                    .child(t(if c.read { "R" } else { "W" }, MONO, tone))
                    .child(t(format!("{:02X}", c.reg), MONO, ui.ink))
                    .child(t(register_name(c.reg), BODY, ui.dim)),
                t(c.previous.map_or(String::new(), |v| format!("{v:04X}")), MONO, ui.faint),
                t(format!("{:04X}", c.value), MONO, tone),
                t(meaning(c.reg, c.value, c.read), BODY, ui.ink),
                t(if c.repeats > 0 { format!("{}×", c.repeats) } else { String::new() }, BODY, ui.dim),
            ],
            selected == Some(i),
        ));
    }
    list
}

/// Chooses what the lower table shows.
fn sheets(ui: Ui, assuming: bool) -> El {
    segmented(ui, "Table", &[("Register Changes", false), ("Assumptions", true)], assuming, |s: &mut App, v, _| s.assuming = v)
}

/// Filled when checked on a radio, half when documented, empty when nobody has checked, crossed when sources disagree.
fn mark(ui: Ui, evidence: Evidence, ink: Color) -> El {
    let ring = |s: Shape| s.stroke_path(&rune::Path::arc([6.0, 6.0], 4.5, 0.0, std::f32::consts::TAU), 1.5, LineCap::Butt, ink);
    let s = Shape::new();
    let shape = match evidence {
        Evidence::Measured => s.rounded_rect([0.75, 0.75, 10.5, 10.5], 5.25, ink),
        Evidence::Documented => ring(s.fill(half_disc(), ink)),
        Evidence::Guess => ring(s),
        Evidence::Conflicting => ring(s).line([3.0, 9.0], [9.0, 3.0], 1.5, LineCap::Butt, ink),
    };
    let _ = ui;
    canvas(shape).size(12.0, 12.0).a11y_hidden()
}

fn half_disc() -> Vec<[f32; 2]> {
    (0..=16).map(|i| std::f32::consts::PI * (0.5 + i as f32 / 16.0)).map(|a| [6.0 + 4.5 * a.cos(), 6.0 + 4.5 * a.sin()]).collect()
}

/// What this run leaned on in the model, least certain first.
fn assumptions(app: &App, ui: Ui, rows: usize) -> El {
    let relied: Vec<&'static Assumption> =
        app.session.as_ref().map_or(vec![], |s| s.m.board.assumptions_relied().iter().filter_map(|a| assumption(a.0)).collect());
    let picked = relied.iter().find(|a| Some(a.key) == app.picked).or(relied.first()).copied();
    let open = relied.iter().filter(|a| a.evidence <= Evidence::Guess).count();
    let mut list = col().w(320.0).pl(8.0);
    // The strongest come last, so they are the ones to drop when the window is short.
    let shown = if relied.len() > rows { rows - 1 } else { relied.len() };
    for a in &relied[..shown] {
        let key = a.key;
        let on = picked.is_some_and(|p| p.key == key);
        list = list.child(
            row()
                .key(format!("assumption/{key}"))
                .role("radio")
                .checked(on)
                .label(format!("{}, {}", a.title, a.evidence.label()))
                .focusable(true)
                .w_full()
                .h(ROW)
                .px(8.0)
                .gap(8.0)
                .center_y()
                .radius(5.0)
                .fill(if on { ui.you_soft } else { Color::TRANSPARENT })
                .on_press(move |s: &mut App| s.picked = Some(key))
                .child(mark(ui, a.evidence, if a.evidence <= Evidence::Guess { ui.ink } else { ui.dim }))
                .child(t(a.title, BODY, ui.ink).a11y_hidden()),
        );
    }
    if shown < relied.len() {
        list = list.child(row().h(ROW).pl(28.0).center_y().child(t(format!("{} more, all better supported", relied.len() - shown), SMALL, ui.dim)));
    }
    let detail = picked.map_or(el(), |a| {
        col()
            .grow(1.0)
            .flex_basis(0.0)
            .pl(20.0)
            .pr(16.0)
            .pt(3.0)
            .gap(12.0)
            .child(col().w_full().gap(3.0).child(t(a.title, STRONG, ui.ink)).child(row().gap(6.0).center_y().child(mark(ui, a.evidence, ui.dim)).child(t(evidence(a.evidence), SMALL, ui.dim))))
            .child(para(a.basis, BODY, ui.ink))
            .child(col().w_full().gap(3.0).child(t("Still open", SMALL_STRONG, ui.dim)).child(para(a.open, BODY, ui.ink)))
    });
    col()
        .w_full()
        .child(
            row().w_full().h(38.0).px(16.0).center_y().justify_between().child(sheets(ui, true)).child(t(
                format!("This run relies on {}, {open} not settled", relied.len()),
                SMALL,
                ui.dim,
            )),
        )
        .child(row().w_full().child(list).child(detail))
}

fn evidence(e: Evidence) -> &'static str {
    match e {
        Evidence::Conflicting => "Sources disagree",
        Evidence::Guess => "Nobody has checked this",
        Evidence::Documented => "Documented, not checked on a radio",
        Evidence::Measured => "Seen on limehawk's radio",
    }
}

fn line(ui: Ui, cells: [El; 6], selected: bool) -> El {
    let [time, reg, from, to, meaning, repeats] = cells;
    row()
        .w_full()
        .h(ROW)
        .px(16.0)
        .center_y()
        .fill(if selected { ui.you_soft } else { Color::TRANSPARENT })
        .child(cell(84.0, time))
        .child(cell(192.0, reg))
        .child(cell(56.0, from))
        .child(cell(56.0, to))
        .child(row().grow(1.0).child(meaning))
        .child(repeats)
}

// ---- Conditions ------------------------------------------------------------------------------

fn stepper(ui: Ui, name: &'static str, value: String, act: fn(&mut App, i32)) -> El {
    let arrow = move |label: &'static str, left: bool, by: i32| {
        let points: [[f32; 2]; 3] = if left { [[6.0, 1.5], [2.5, 5.0], [6.0, 8.5]] } else { [[3.0, 1.5], [6.5, 5.0], [3.0, 8.5]] };
        el().key(format!("{name}/{label}"))
            .role("button")
            .label(format!("{label} {name}"))
            .focusable(true)
            .size(24.0, 22.0)
            .center()
            .radius(5.0)
            .hover_fill(ui.key)
            .on_press(move |s: &mut App| act(s, by))
            .child(canvas(Shape::new().stroke(points, 1.5, ui.ink)).size(9.0, 10.0).a11y_hidden())
    };
    row().center_y().h(26.0).padding(2.0).radius(7.0).fill(ui.track).child(arrow("Previous", true, -1)).child(el().w(72.0).center().child(t(value, BODY, ui.ink))).child(arrow("Next", false, 1))
}

pub fn conditions(app: &App, ui: Ui) -> El {
    let Some(session) = &app.session else {
        return col().w(RIGHT).h_full().fill(ui.pane);
    };
    let status = session.status();
    let signal = status.signal;
    let mut carrier = col()
        .w_full()
        .gap(8.0)
        .child(field(
            ui,
            "Carrier",
            switch(ui, "Carrier on", signal.on, |s: &mut App| s.signal(|g| g.on = !g.on)),
        ))
        .child(
            col()
                .w_full()
                .child(field(ui, "Level", t(dbm(signal.dbm), BODY, if signal.on { ui.you } else { ui.dim })))
                .child(slider(ui, "Carrier level", signal.dbm, (-130.0, -40.0), 1.0, signal.on, |s: &mut App, v| s.signal(|g| g.dbm = v))),
        )
        .child(segmented(ui, "Carrier frequency", &[("On frequency", true), ("Fixed", false)], signal.follow_tuned, |s: &mut App, follow, _| {
            let tuned = s.session.as_ref().map_or(0, |x| x.status().freq_hz);
            s.signal(|g| {
                g.follow_tuned = follow;
                if !follow {
                    g.freq_hz = tuned;
                }
            });
        }));
    if !signal.follow_tuned {
        carrier = carrier.child(field(
            ui,
            "MHz",
            stepper(ui, "carrier frequency", format!("{:.4}", signal.freq_hz as f64 / 1e6), |s, by| {
                s.signal(|g| g.freq_hz = g.freq_hz.saturating_add_signed(i64::from(by) * 12_500))
            }),
        ));
    }
    carrier = carrier.child(field(ui, "Tone", stepper(ui, "tone", if signal.tone.label() == "off" { "Off".into() } else { signal.tone.label() }, |s, by| s.signal(|g| g.tone = g.tone.step(by)))));

    let settle = app.settle.get();
    let model = col()
        .w_full()
        .gap(8.0)
        .child(field(ui, "After a retune", el()))
        .child(segmented(
            ui,
            "After a retune",
            &[("Measured", Settle::Measured), ("1 ms", Settle::Step(0.001)), ("20 ms", Settle::Step(0.02))],
            settle,
            |s: &mut App, v, _| s.settle.set(v),
        ))
        .child(para(
            match settle {
                Settle::Measured => "RSSI climbs for 20 ms and squelch waits 11 ms, as limehawk saw on a radio.",
                Settle::Step(_) => "A simplification: RSSI holds the noise floor, then jumps. Squelch doesn't wait.",
            },
            SMALL,
            ui.dim,
        ))
        .child(field(ui, "FM chip can be read", switch(ui, "FM chip can be read", app.fm_reads.get(), |s: &mut App| s.fm_reads.set(!s.fm_reads.get()))));

    let power = col()
        .w_full()
        .child(field(ui, "Battery reading", t(format!("{}", status.battery_raw), BODY, ui.you)))
        .child(slider(ui, "Battery reading", f64::from(status.battery_raw), (2400.0, 4095.0), 5.0, true, |s: &mut App, v| {
            s.act(Action::SetBattery(v as u16))
        }))
        .child(field(ui, "Backlight", t(format!("{}%", status.backlight_pct), BODY, ui.read)));

    let speed = segmented(ui, "Speed", &[("¼×", 0.25), ("1×", 1.0), ("4×", 4.0)], status.speed, |s: &mut App, v, _| s.act(Action::SetSpeed(v)));

    col()
        .w(RIGHT)
        .h_full()
        .padding(20.0)
        .gap(18.0)
        .fill(ui.pane)
        .child(section(ui, "Signal at the antenna", carrier))
        .child(hrule(ui).fill(ui.track))
        .child(section(ui, "Chip model", model))
        .child(hrule(ui).fill(ui.track))
        .child(section(ui, "Power", power))
        .child(hrule(ui).fill(ui.track))
        .child(section(ui, "Emulated speed", speed))
}
