//! What the island shows and where you can click. Everything is laid out in DIPs inside the swap chain;
//! the window itself only covers the pill.
//!
//! Look: "Iridescent Aura" liquid glass. The home view is tinted from the album art, More and Wi-Fi turn a calm
//! twilight blue with an ice-blue rim, Claude's prompts a warm amber. Tints cross-fade (see `Theme::approach`).

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use crate::awake::{Awake, Mode, fmt_duration};
use crate::render::{Color, Image, Rect, Renderer, Stop};
use crate::state::*;
use crate::usage::Usage;
use crate::wifi::WifiState;

pub const WIN_W: f32 = 460.0;
pub const WIN_H: f32 = 440.0;
pub const TOP: f32 = 6.0;

const WHITE: Color = [1.0, 1.0, 1.0, 1.0];
const SOFT: Color = [1.0, 1.0, 1.0, 0.78];
const GREY: Color = [1.0, 1.0, 1.0, 0.6];
const DIM: Color = [1.0, 1.0, 1.0, 0.14];
const CLAUDE: Color = [0.851, 0.467, 0.341, 1.0];
const RED: Color = [1.0, 0.33, 0.30, 1.0];
/// Electric ice blue (#7DD3FC).
const ICE: Color = [0.49, 0.827, 0.988, 1.0];
const NAVY: Color = [0.04, 0.09, 0.2, 1.0];

/// How long the hover ripple runs.
const RIPPLE: Duration = Duration::from_millis(650);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum View {
    Compact,
    Home,
    Permission,
    Ask,
    Notice,
    Wifi,
    More,
}

impl View {
    /// Views that stay open on their own until answered.
    pub fn forced(self) -> bool {
        matches!(self, View::Permission | View::Ask)
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Preset {
    Off,
    Minutes(u32),
    Indefinite,
}

#[derive(Clone, Copy, Debug)]
pub enum Action {
    Expand,
    OpenMedia,
    Toggle,
    Next,
    Prev,
    Seek { x: f32, w: f32 },
    Allow,
    Deny,
    Terminal,
    Yes,
    No,
    Awake(Preset),
    Screen,
    Dismiss,
    OpenWifi,
    OpenMore,
    Back,
    WifiScan,
    WifiConnect(usize),
    WifiDisconnect,
    /// Open a settings page or URI (e.g. "ms-settings:privacy-location").
    OpenUri(&'static str),
}

pub struct Zone {
    pub rect: Rect,
    pub action: Action,
}

pub struct Model {
    pub media: Option<MediaInfo>,
    pub art: Option<(u64, Image)>,
    pub sessions: HashMap<String, Session>,
    pub progress: Vec<ProgressItem>,
    pub perms: VecDeque<PermReq>,
    pub asks: VecDeque<AskReq>,
    pub notice: Option<Notice>,
    pub awake: Awake,
    pub wifi: WifiState,
    pub usage: Usage,
    /// Mouse position (DIP) while it is over the island.
    pub pointer: Option<(f32, f32)>,
    /// When the mouse moved onto the control under it, and where it came in (ripple origin).
    pub hover_since: Instant,
    pub hover_from: (f32, f32),
}

impl Model {
    pub fn latest_session(&self) -> Option<&Session> {
        self.sessions.values().max_by_key(|s| s.updated)
    }

    /// The Claude Code session to show: only while Claude is actually working. A session that has gone quiet
    /// for 10 minutes (e.g. its terminal was closed mid-task) counts as finished.
    pub fn shown_session(&self) -> Option<&Session> {
        self.latest_session().filter(|s| s.working && s.updated.elapsed() < Duration::from_secs(600))
    }

    fn working_session(&self) -> Option<&Session> {
        self.shown_session()
    }

    /// The collapsed pill has a label to show: a playing track, Claude working, or a progress item.
    /// Otherwise (paused or no media, keep-awake alone) it stays short.
    fn compact_activity(&self) -> bool {
        self.media.as_ref().is_some_and(|md| md.playing) || self.working_session().is_some() || !self.progress.is_empty()
    }

    fn usage_shown(&self) -> bool {
        self.usage.session.is_some() || self.usage.weekly.is_some() || !self.usage.problem.is_empty()
    }

    /// Whether the expanded view changes every second (track time, countdown).
    pub fn ticking(&self) -> bool {
        self.media.as_ref().is_some_and(|m| m.playing && m.duration > 0.0) || matches!(self.awake.mode, Mode::Until(_))
    }

    fn hot(&self, r: Rect) -> bool {
        self.pointer.is_some_and(|(x, y)| r.contains(x, y))
    }

    /// A hover ripple is still running (keep drawing frames).
    pub fn hover_animating(&self) -> bool {
        self.pointer.is_some() && self.hover_since.elapsed() < RIPPLE
    }
}

// ---------- theme ----------

/// The glass tint: base gradient, rim gradient, and two accents (progress glow, usage ring).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Theme {
    c: [Color; 6],
}

impl Theme {
    fn base(&self) -> Color {
        self.c[0]
    }
    fn base2(&self) -> Color {
        self.c[1]
    }
    fn rim0(&self) -> Color {
        self.c[2]
    }
    fn rim1(&self) -> Color {
        self.c[3]
    }
    fn accent(&self) -> Color {
        self.c[4]
    }
    fn accent2(&self) -> Color {
        self.c[5]
    }

    /// Eases toward `to`; true once there.
    pub fn approach(&mut self, to: &Theme, dt: f32) -> bool {
        let k = 1.0 - (-dt.clamp(0.0, 0.05) * 9.0).exp();
        let mut done = true;
        for (a, b) in self.c.iter_mut().zip(to.c.iter()) {
            for (x, y) in a.iter_mut().zip(b.iter()) {
                let d = y - *x;
                if d.abs() > 0.004 {
                    *x += d * k;
                    done = false;
                } else {
                    *x = *y;
                }
            }
        }
        done
    }
}

/// The tint for a view: album-art aura at home, twilight blue for system pages, warm for Claude.
pub fn theme(v: View, m: &Model) -> Theme {
    match v {
        View::More | View::Wifi => Theme {
            c: [
                [0.094, 0.149, 0.259, 0.93],
                [0.07, 0.15, 0.36, 0.95],
                [0.49, 0.827, 0.988, 0.75],
                [0.49, 0.827, 0.988, 0.4],
                ICE,
                ICE,
            ],
        },
        View::Permission | View::Ask | View::Notice => Theme {
            c: [
                hsl(18.0, 0.42, 0.15, 0.94),
                hsl(345.0, 0.38, 0.11, 0.95),
                hsl(22.0, 0.85, 0.66, 0.75),
                hsl(330.0, 0.6, 0.68, 0.45),
                CLAUDE,
                hsl(28.0, 0.85, 0.74, 1.0),
            ],
        },
        View::Home | View::Compact => aura(m.art.as_ref().map(|(_, img)| img.accent)),
    }
}

fn aura(accent: Option<Color>) -> Theme {
    let (h, s) = accent.map(hue_sat).unwrap_or((262.0, 0.6));
    // Grey artwork gives a muted tint rather than a random hue.
    let s = if s < 0.12 { 0.22 } else { s.clamp(0.4, 0.8) };
    Theme {
        c: [
            hsl(h, s * 0.75, 0.18, 0.93),
            hsl(h + 28.0, s * 0.7, 0.11, 0.95),
            hsl(h - 30.0, 0.85, 0.72, 0.8),
            [0.49, 0.83, 0.99, 0.5],
            hsl(h, 0.9, 0.7, 1.0),
            hsl(h + 35.0, 0.8, 0.8, 1.0),
        ],
    }
}

fn hsl(h: f32, s: f32, l: f32, a: f32) -> Color {
    let h = h.rem_euclid(360.0) / 60.0;
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    [r + m, g + m, b + m, a]
}

fn hue_sat(c: Color) -> (f32, f32) {
    let (r, g, b) = (c[0], c[1], c[2]);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    if d < 1e-4 {
        return (0.0, 0.0);
    }
    let l = (max + min) / 2.0;
    let s = d / (1.0 - (2.0 * l - 1.0).abs()).max(1e-4);
    let h = if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (h, s.min(1.0))
}

fn alpha(c: Color, a: f32) -> Color {
    [c[0], c[1], c[2], a]
}

fn lighten(c: Color, k: f32) -> Color {
    [c[0] + (1.0 - c[0]) * k, c[1] + (1.0 - c[1]) * k, c[2] + (1.0 - c[2]) * k, c[3]]
}

fn inset(r: Rect, d: f32) -> Rect {
    Rect::new(r.x + d, r.y + d, r.w - 2.0 * d, r.h - 2.0 * d)
}

// ---------- sizes ----------

const PAD: f32 = 18.0;
/// Collapsed pill height; idle it is three times as wide as it is tall.
const COMPACT_H: f32 = 34.0;
const WIDE: f32 = 420.0;
const MEDIA_H: f32 = 118.0;
const CARD_H: f32 = 60.0;
const CARD_GAP: f32 = 12.0;
const FOOTER_H: f32 = 40.0;
const TOP_BAR: f32 = 38.0;
const WIFI_LIST_ROWS: usize = 5;
const NET_ROW: f32 = 40.0;

/// Quick links on the More page: (label, URI, icon).
const SHORTCUTS: [(&str, &str, Glyph); 4] = [
    ("Bluetooth", "ms-settings:bluetooth", Glyph::Bluetooth),
    ("Sound", "ms-settings:sound", Glyph::Sound),
    ("Display", "ms-settings:display", Glyph::Display),
    ("Settings", "ms-settings:", Glyph::Sliders),
];

pub fn size(v: View, m: &Model) -> (f32, f32) {
    match v {
        View::Compact => (if m.compact_activity() { 210.0 } else { COMPACT_H * 3.0 }, COMPACT_H),
        View::Home => {
            let mut h = PAD;
            if m.media.is_some() {
                h += MEDIA_H;
            }
            if m.shown_session().is_some() || m.usage_shown() {
                h += CARD_H + CARD_GAP;
            }
            h += m.progress.len().min(2) as f32 * (CARD_H + CARD_GAP);
            (WIDE, h + FOOTER_H + 16.0)
        }
        View::More => (WIDE, 16.0 + TOP_BAR + 12.0 + 64.0 + 16.0 + 20.0 + 10.0 + 46.0 + 16.0 + 66.0 + 18.0),
        View::Permission => (440.0, 178.0),
        View::Ask => (410.0, 150.0),
        View::Notice => (350.0, 66.0),
        View::Wifi => (WIDE, wifi_height(&m.wifi)),
    }
}

/// Location is off and Windows gave us no networks: show the explanation instead of a list.
fn wifi_blocked(w: &WifiState) -> bool {
    w.blocked && w.networks.is_empty()
}

/// Networks other than the connected one, with their index in `networks`.
fn other_networks(w: &WifiState) -> Vec<usize> {
    (0..w.networks.len()).filter(|&i| w.current.as_deref() != Some(w.networks[i].ssid.as_str())).take(WIFI_LIST_ROWS).collect()
}

fn wifi_height(w: &WifiState) -> f32 {
    let mut h = 16.0 + TOP_BAR + 12.0;
    if wifi_blocked(w) {
        h += 22.0 + 42.0 + 6.0 + 44.0;
    } else {
        if w.current.is_some() {
            h += 70.0 + 10.0;
        }
        let others = other_networks(w).len();
        if others == 0 {
            if w.current.is_none() || !w.status.is_empty() {
                h += 34.0;
            }
        } else {
            h += others as f32 * NET_ROW;
            if !w.status.is_empty() {
                h += 24.0;
            }
        }
        h += 6.0 + 44.0;
    }
    h + 18.0
}

pub fn target_rect(v: View, m: &Model) -> Rect {
    let (w, h) = size(v, m);
    Rect::new((WIN_W - w) / 2.0, TOP, w, h)
}

// ---------- drawing ----------

/// Draws the island: `pill` is its current (animated) shape, `t` the layout of the view it is heading to.
#[allow(clippy::too_many_arguments)]
pub fn draw(r: &Renderer, m: &Model, v: View, pill: Rect, t: Rect, alpha: f32, th: &Theme, zones: &mut Vec<Zone>) {
    r.set_alpha(1.0);
    let radius = (pill.h / 2.0).min(26.0);
    glass(r, pill, radius, th);
    if v == View::Compact {
        zones.push(Zone { rect: pill, action: Action::Expand });
    }
    if alpha <= 0.02 {
        return;
    }
    r.push_clip(pill);
    r.set_alpha(alpha);
    match v {
        View::Compact => compact(r, m, t, th),
        View::Home => home(r, m, t, th, zones),
        View::Permission => permission(r, m, t, zones),
        View::Ask => ask(r, m, t, zones),
        View::Notice => notice(r, m, t, zones),
        View::Wifi => wifi(r, m, t, zones),
        View::More => more(r, m, t, zones),
    }
    r.pop_clip();
    r.set_alpha(1.0);
}

/// The liquid-glass slab: tinted gradient, a soft aura of the accent, a top sheen and an iridescent rim.
fn glass(r: &Renderer, p: Rect, radius: f32, th: &Theme) {
    r.fill_rrect_linear(p, radius, (p.x, p.y), (p.right(), p.bottom()), &[(0.0, th.base()), (1.0, th.base2())]);
    let a = th.accent();
    r.fill_rrect_radial(p, radius, (p.x + p.w * 0.3, p.y + p.h * 0.15), p.w * 0.55, p.h * 0.8, &[(0.0, alpha(a, 0.2)), (1.0, alpha(a, 0.0))]);
    let b = th.rim1();
    r.fill_rrect_radial(p, radius, (p.right() - p.w * 0.12, p.bottom()), p.w * 0.5, p.h * 0.6, &[(0.0, alpha(b, 0.1)), (1.0, alpha(b, 0.0))]);
    r.fill_rrect_linear(p, radius, (p.x, p.y), (p.x, p.y + p.h.min(110.0)), &[(0.0, [1.0, 1.0, 1.0, 0.07]), (1.0, [1.0, 1.0, 1.0, 0.0])]);
    let e = inset(p, 0.6);
    r.stroke_rrect_linear(
        e,
        radius - 0.6,
        1.2,
        (p.x, p.y),
        (p.right(), p.bottom()),
        &[(0.0, th.rim0()), (0.5, alpha(th.rim0(), 0.12)), (1.0, th.rim1())],
    );
}

/// A faint ring of light spreading from where the mouse came in.
fn ripple(r: &Renderer, m: &Model, rect: Rect, radius: f32, c: Color) {
    if !m.hot(rect) {
        return;
    }
    let t = m.hover_since.elapsed().as_secs_f32() / RIPPLE.as_secs_f32();
    if t >= 1.0 {
        return;
    }
    let reach = rect.w.max(rect.h) * 1.2;
    let rad = 4.0 + reach * (1.0 - (1.0 - t).powi(3));
    let a = 0.28 * (1.0 - t);
    let stops: [Stop; 4] = [(0.0, alpha(c, 0.0)), (0.7, alpha(c, a * 0.25)), (0.9, alpha(c, a)), (1.0, alpha(c, 0.0))];
    r.fill_rrect_radial(rect, radius, m.hover_from, rad, rad, &stops);
}

/// A frosted card sitting on the glass.
fn card(r: &Renderer, m: &Model, rect: Rect, radius: f32, hover: bool) {
    let hot = hover && m.hot(rect);
    r.fill_rrect(rect, radius, [1.0, 1.0, 1.0, if hot { 0.11 } else { 0.065 }]);
    r.fill_rrect_linear(rect, radius, (rect.x, rect.y), (rect.x, rect.bottom()), &[(0.0, [1.0, 1.0, 1.0, 0.05]), (1.0, [1.0, 1.0, 1.0, 0.0])]);
    r.stroke_rrect(inset(rect, 0.5), radius - 0.5, 1.0, [1.0, 1.0, 1.0, if hot { 0.26 } else { 0.12 }]);
    if hover {
        ripple(r, m, rect, radius, WHITE);
    }
}

#[derive(Clone, Copy)]
enum Fill {
    /// Frosted, like a card.
    Glass,
    /// Brighter frosted (the main button of a row).
    Strong,
    /// Dark recessed well.
    Dark,
    /// Lit, glowing in a colour.
    Glow(Color),
}

fn pill_bg(r: &Renderer, m: &Model, rect: Rect, fill: Fill) {
    let radius = rect.h.min(rect.w) / 2.0;
    let hot = m.hot(rect);
    match fill {
        Fill::Glass => card(r, m, rect, radius, true),
        Fill::Strong => {
            r.fill_rrect(rect, radius, [1.0, 1.0, 1.0, if hot { 0.2 } else { 0.14 }]);
            r.fill_rrect_linear(rect, radius, (rect.x, rect.y), (rect.x, rect.bottom()), &[(0.0, [1.0, 1.0, 1.0, 0.08]), (1.0, [1.0, 1.0, 1.0, 0.0])]);
            r.stroke_rrect(inset(rect, 0.5), radius - 0.5, 1.0, [1.0, 1.0, 1.0, if hot { 0.34 } else { 0.22 }]);
            ripple(r, m, rect, radius, WHITE);
        }
        Fill::Dark => {
            r.fill_rrect(rect, radius, [0.02, 0.04, 0.11, if hot { 0.78 } else { 0.62 }]);
            r.stroke_rrect(inset(rect, 0.5), radius - 0.5, 1.0, [1.0, 1.0, 1.0, if hot { 0.2 } else { 0.07 }]);
        }
        Fill::Glow(c) => {
            r.glow(rect, radius, 10.0, alpha(c, 0.42));
            r.fill_rrect_linear(rect, radius, (rect.x, rect.y), (rect.x, rect.bottom()), &[(0.0, lighten(c, 0.3)), (1.0, c)]);
            let hi = inset(rect, 2.0);
            r.fill_rrect_linear(hi, radius - 2.0, (hi.x, hi.y), (hi.x, hi.y + hi.h * 0.6), &[(0.0, [1.0, 1.0, 1.0, 0.4]), (1.0, [1.0, 1.0, 1.0, 0.0])]);
            if hot {
                r.stroke_rrect(inset(rect, 0.5), radius - 0.5, 1.2, [1.0, 1.0, 1.0, 0.6]);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn pill(r: &Renderer, m: &Model, rect: Rect, label: &str, fill: Fill, text: Color, action: Action, zones: &mut Vec<Zone>) {
    pill_bg(r, m, rect, fill);
    r.text(label, rect, &r.fonts.label_center, text);
    zones.push(Zone { rect, action });
}

/// "‹ Title" pill at the top-left of a sub-page.
fn back_pill(r: &Renderer, m: &Model, x: f32, y: f32, title: &str, zones: &mut Vec<Zone>) {
    let w = 62.0 + title.chars().count() as f32 * 8.0;
    let rect = Rect::new(x, y, w, TOP_BAR);
    pill_bg(r, m, rect, Fill::Glass);
    chevron(r, x + 22.0, y + TOP_BAR / 2.0, 11.0, -1.0, WHITE);
    r.text(title, Rect::new(x + 38.0, y, w - 44.0, TOP_BAR), &r.fonts.heading, WHITE);
    zones.push(Zone { rect, action: Action::Back });
}

// ---------- compact ----------

fn compact(r: &Renderer, m: &Model, t: Rect, th: &Theme) {
    let f = &r.fonts;
    let cy = t.y + t.h / 2.0;
    let mut left = t.x + 10.0;
    let mut right = t.right() - 12.0;

    let working = m.working_session();
    if working.is_some() {
        r.circle(left + 6.0, cy, 7.0, alpha(CLAUDE, 0.25));
        r.circle(left + 6.0, cy, 4.5, CLAUDE);
        left += 18.0;
    } else if m.media.is_some() {
        let art = Rect::new(left - 4.0, t.y + 6.0, 22.0, 22.0);
        match &m.art {
            Some((_, img)) => r.image(img, art, 7.0),
            None => {
                r.fill_rrect(art, 7.0, DIM);
                glyph(r, Glyph::Note, art.x + 11.0, art.y + 11.0, 12.0, WHITE);
            }
        }
        left += 26.0;
    }

    if m.awake.active() {
        r.circle(right - 5.0, cy, 6.5, alpha(ICE, 0.25));
        r.circle(right - 5.0, cy, 3.5, ICE);
        right -= 18.0;
    }
    if m.media.as_ref().is_some_and(|md| md.playing) && working.is_none() {
        for (i, h) in [7.0, 12.0, 9.0].iter().enumerate() {
            let x = right - 14.0 + i as f32 * 5.0;
            r.fill_rrect(Rect::new(x, cy - h / 2.0, 3.0, *h), 1.5, th.accent2());
        }
        right -= 22.0;
    }

    // Label and optional progress, most important first.
    let mut label = String::new();
    let mut frac = None;
    if let Some(s) = working {
        let (d, total, current) = s.progress();
        let what = if !current.is_empty() { current } else if !s.step.is_empty() { s.step.clone() } else { s.project.clone() };
        label = if total > 0 { format!("{d}/{total} · {what}") } else { what };
        if total > 0 {
            frac = Some(d as f32 / total as f32);
        }
    } else if let Some(p) = m.progress.first() {
        label = match p.value {
            Some(v) => format!("{} · {}%", p.title, (v * 100.0).round()),
            None => p.title.clone(),
        };
        frac = p.value;
    } else if let Some(md) = &m.media {
        label = md.title.clone();
    }
    if t.w > 180.0 && !label.is_empty() {
        r.text(&label, Rect::new(left, t.y, (right - left - 4.0).max(0.0), t.h), &f.compact, WHITE);
    }
    if let Some(p) = frac {
        let bar = Rect::new(t.x + 18.0, t.bottom() - 5.0, t.w - 36.0, 2.5);
        r.fill_rrect(bar, 1.25, DIM);
        r.fill_rrect(Rect::new(bar.x, bar.y, bar.w * p.clamp(0.0, 1.0), bar.h), 1.25, CLAUDE);
    }
}

// ---------- home ----------

fn home(r: &Renderer, m: &Model, t: Rect, th: &Theme, zones: &mut Vec<Zone>) {
    let x = t.x + PAD;
    let w = t.w - 2.0 * PAD;
    let mut y = t.y + PAD;
    if let Some(md) = &m.media {
        media_block(r, m, md, x, y, w, th, zones);
        y += MEDIA_H;
    }
    if let Some(s) = m.shown_session() {
        session_card(r, m, s, x, y, w, th);
        y += CARD_H + CARD_GAP;
    } else if m.usage_shown() {
        usage_card(r, m, x, y, w, th);
        y += CARD_H + CARD_GAP;
    }
    for p in m.progress.iter().take(2) {
        progress_card(r, m, p, x, y, w, th);
        y += CARD_H + CARD_GAP;
    }
    footer(r, m, x, y, w, zones);
}

fn fmt_time(sec: f64) -> String {
    let s = sec.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

#[allow(clippy::too_many_arguments)]
fn media_block(r: &Renderer, m: &Model, md: &MediaInfo, x: f32, y: f32, w: f32, th: &Theme, zones: &mut Vec<Zone>) {
    let f = &r.fonts;
    // Album art floats above the glass: drop shadow, specular sheen, thin edge.
    let art = Rect::new(x, y, 68.0, 68.0);
    r.glow(Rect::new(art.x + 3.0, art.y + 6.0, art.w - 6.0, art.h - 6.0), 16.0, 10.0, [0.0, 0.0, 0.0, 0.5]);
    match &m.art {
        Some((_, img)) => r.image(img, art, 16.0),
        None => {
            let a = th.accent();
            r.fill_rrect_linear(art, 16.0, (art.x, art.y), (art.right(), art.bottom()), &[(0.0, lighten(a, 0.25)), (1.0, alpha(hsl(hue_sat(a).0, 0.5, 0.3, 1.0), 1.0))]);
            glyph(r, Glyph::Note, art.x + 34.0, art.y + 34.0, 28.0, WHITE);
        }
    }
    r.fill_rrect_linear(art, 16.0, (art.x, art.y), (art.x + art.w * 0.7, art.bottom()), &[(0.0, [1.0, 1.0, 1.0, 0.26]), (0.45, [1.0, 1.0, 1.0, 0.0])]);
    r.stroke_rrect(inset(art, 0.5), 15.5, 1.0, [1.0, 1.0, 1.0, 0.14]);

    let tx = x + 84.0;
    let tw = w - 84.0 - 124.0;
    r.text(&md.title, Rect::new(tx, y + 11.0, tw, 24.0), &f.heading, WHITE);
    r.text(&md.artist, Rect::new(tx, y + 36.0, tw, 20.0), &f.body, GREY);
    // Click the artwork or the title to open the player.
    zones.push(Zone { rect: art, action: Action::OpenMedia });
    zones.push(Zone { rect: Rect::new(tx, y, tw, 68.0), action: Action::OpenMedia });

    let cx = x + w - 114.0;
    let prev = Rect::new(cx, y + 20.0, 30.0, 30.0);
    let play = Rect::new(cx + 42.0, y + 18.0, 34.0, 34.0);
    let next = Rect::new(cx + 86.0, y + 20.0, 30.0, 30.0);
    for b in [prev, play, next] {
        if m.hot(b) {
            r.circle(b.x + b.w / 2.0, b.y + b.h / 2.0, b.w / 2.0 + 4.0, [1.0, 1.0, 1.0, 0.09]);
        }
    }
    icon_prev(r, prev);
    if md.playing { icon_pause(r, play) } else { icon_play(r, play) }
    icon_next(r, next);
    zones.push(Zone { rect: prev, action: Action::Prev });
    zones.push(Zone { rect: play, action: Action::Toggle });
    zones.push(Zone { rect: next, action: Action::Next });

    if md.duration > 1.0 {
        let pos = md.position_now();
        let bar = Rect::new(x, y + 86.0, w, 6.0);
        r.fill_rrect(bar, 3.0, [0.0, 0.0, 0.0, 0.32]);
        let fw = (w * (pos / md.duration) as f32).clamp(0.0, w);
        let a = th.accent();
        if fw > 1.0 {
            let fill = Rect::new(x, bar.y, fw, bar.h);
            r.glow(fill, 3.0, 8.0, alpha(a, 0.45));
            r.fill_rrect_linear(fill, 3.0, (x, bar.y), (x + fw.max(40.0), bar.y), &[(0.0, alpha(a, 0.95)), (1.0, [1.0, 1.0, 1.0, 0.95])]);
        }
        let ty = bar.y + bar.h / 2.0;
        r.circle(x + fw, ty, 8.0, [1.0, 1.0, 1.0, 0.2]);
        r.circle(x + fw, ty, 5.5, [0.96, 0.96, 1.0, 0.92]);
        zones.push(Zone { rect: Rect::new(x, y + 76.0, w, 24.0), action: Action::Seek { x, w } });
        r.text(&fmt_time(pos), Rect::new(x, y + 98.0, 70.0, 16.0), &f.small, GREY);
        r.text(&format!("-{}", fmt_time(md.duration - pos)), Rect::new(x + w - 70.0, y + 98.0, 70.0, 16.0), &f.small_right, GREY);
    }
}

fn icon_play(r: &Renderer, b: Rect) {
    let (cx, cy) = (b.x + b.w / 2.0, b.y + b.h / 2.0);
    r.polygon(&[(cx - 6.0, cy - 9.5), (cx + 10.0, cy), (cx - 6.0, cy + 9.5)], WHITE);
}

fn icon_pause(r: &Renderer, b: Rect) {
    let (cx, cy) = (b.x + b.w / 2.0, b.y + b.h / 2.0);
    r.fill_rrect(Rect::new(cx - 8.0, cy - 9.5, 5.5, 19.0), 2.0, WHITE);
    r.fill_rrect(Rect::new(cx + 2.5, cy - 9.5, 5.5, 19.0), 2.0, WHITE);
}

fn icon_next(r: &Renderer, b: Rect) {
    let (cx, cy) = (b.x + b.w / 2.0, b.y + b.h / 2.0);
    r.polygon(&[(cx - 8.0, cy - 7.0), (cx + 2.0, cy), (cx - 8.0, cy + 7.0)], WHITE);
    r.polygon(&[(cx - 1.0, cy - 7.0), (cx + 9.0, cy), (cx - 1.0, cy + 7.0)], WHITE);
}

fn icon_prev(r: &Renderer, b: Rect) {
    let (cx, cy) = (b.x + b.w / 2.0, b.y + b.h / 2.0);
    r.polygon(&[(cx + 8.0, cy - 7.0), (cx - 2.0, cy), (cx + 8.0, cy + 7.0)], WHITE);
    r.polygon(&[(cx + 1.0, cy - 7.0), (cx - 9.0, cy), (cx + 1.0, cy + 7.0)], WHITE);
}

/// Claude plan usage ring: the track's accent below 80 %, red from 80 %, the number inside.
fn usage_ring(r: &Renderer, cx: f32, cy: f32, pct: Option<u32>, th: &Theme) {
    const R: f32 = 17.0;
    const W: f32 = 3.6;
    r.ring(cx, cy, R, W, [1.0, 1.0, 1.0, 0.12]);
    let cell = Rect::new(cx - R, cy - R, 2.0 * R, 2.0 * R);
    match pct {
        Some(p) => {
            let c = if p >= 80 { RED } else { th.accent2() };
            r.arc(cx, cy, R, p as f32 / 100.0, W, c);
            r.text(&format!("{}%", p.min(100)), cell, &r.fonts.ring, WHITE);
        }
        None => r.text("–", cell, &r.fonts.ring, GREY),
    }
}

/// The right-hand column of a card: a small caption over a bold value.
fn card_value(r: &Renderer, x: f32, y: f32, w: f32, caption: &str, value: &str, color: Color) {
    r.text(caption, Rect::new(x + w - 130.0, y + 10.0, 114.0, 18.0), &r.fonts.small_right, GREY);
    r.text(value, Rect::new(x + w - 130.0, y + 28.0, 114.0, 22.0), &r.fonts.heading_right, color);
}

fn usage_card(r: &Renderer, m: &Model, x: f32, y: f32, w: f32, th: &Theme) {
    let u = &m.usage;
    let rect = Rect::new(x, y, w, CARD_H);
    card(r, m, rect, 20.0, false);
    usage_ring(r, x + 32.0, y + CARD_H / 2.0, u.session, th);
    let tx = x + 62.0;
    let right = if u.resets.is_empty() { 16.0 } else { 120.0 };
    r.text("Claude usage", Rect::new(tx, y + 9.0, w - 62.0 - right, 22.0), &r.fonts.label, WHITE);
    let summary = match (u.session, u.weekly) {
        (Some(_), Some(wk)) => format!("5-hour limit, {wk}% this week"),
        (Some(_), None) => "5-hour limit".to_string(),
        (None, Some(wk)) => format!("{wk}% this week"),
        _ => u.problem.clone(),
    };
    // Numbers from an earlier check (this one failed): say how old they are instead.
    let (summary, color) = if !u.stale.is_empty() {
        (u.stale.clone(), GREY)
    } else {
        (summary, if u.weekly.is_some_and(|wk| wk >= 80) { RED } else { GREY })
    };
    r.text(&summary, Rect::new(tx, y + 31.0, w - 62.0 - right, 20.0), &r.fonts.body, color);
    if !u.resets.is_empty() {
        card_value(r, x, y, w, "Resets", &u.resets, WHITE);
    }
}

#[allow(clippy::too_many_arguments)]
fn session_card(r: &Renderer, m: &Model, s: &Session, x: f32, y: f32, w: f32, th: &Theme) {
    let u = &m.usage;
    let rect = Rect::new(x, y, w, CARD_H);
    card(r, m, rect, 20.0, false);
    // Plan usage in front of the session status.
    usage_ring(r, x + 32.0, y + CARD_H / 2.0, u.session, th);
    let tx = x + 62.0;
    let tw = w - 62.0 - 110.0;
    r.text(&format!("Claude Code · {}", s.project), Rect::new(tx, y + 9.0, tw, 22.0), &r.fonts.label, WHITE);
    let (done, total, current) = s.progress();
    let line = if !current.is_empty() { current } else if !s.step.is_empty() { s.step.clone() } else { "Thinking…".into() };
    r.text(&line, Rect::new(tx, y + 31.0, tw, 20.0), &r.fonts.body, GREY);
    if total > 0 {
        card_value(r, x, y, w, "Tasks", &format!("{done}/{total}"), WHITE);
        let bar = Rect::new(tx, y + CARD_H - 8.0, w - 62.0 - 18.0, 3.0);
        r.fill_rrect(bar, 1.5, DIM);
        r.fill_rrect(Rect::new(bar.x, bar.y, bar.w * done as f32 / total as f32, bar.h), 1.5, th.accent2());
    } else if let Some(wk) = u.weekly {
        card_value(r, x, y, w, "This week", &format!("{wk}%"), if wk >= 80 { RED } else { WHITE });
    }
}

#[allow(clippy::too_many_arguments)]
fn progress_card(r: &Renderer, m: &Model, p: &ProgressItem, x: f32, y: f32, w: f32, th: &Theme) {
    let rect = Rect::new(x, y, w, CARD_H);
    card(r, m, rect, 20.0, false);
    let cx = x + 32.0;
    let cy = y + CARD_H / 2.0;
    r.ring(cx, cy, 17.0, 3.6, [1.0, 1.0, 1.0, 0.12]);
    match p.value {
        Some(v) => {
            r.arc(cx, cy, 17.0, v, 3.6, th.accent2());
            r.text(&format!("{}%", (v * 100.0).round()), Rect::new(cx - 17.0, cy - 17.0, 34.0, 34.0), &r.fonts.ring, WHITE);
        }
        None => r.text("…", Rect::new(cx - 17.0, cy - 17.0, 34.0, 34.0), &r.fonts.ring, GREY),
    }
    let tx = x + 62.0;
    r.text(&p.title, Rect::new(tx, y + 9.0, w - 80.0, 22.0), &r.fonts.label, WHITE);
    let line = if p.text.is_empty() { "Working…" } else { p.text.as_str() };
    r.text(line, Rect::new(tx, y + 31.0, w - 80.0, 20.0), &r.fonts.body, GREY);
}

/// Bottom of the home view: Wi-Fi, keep awake, and the More button.
fn footer(r: &Renderer, m: &Model, x: f32, y: f32, w: f32, zones: &mut Vec<Zone>) {
    let f = &r.fonts;
    let cy = y + FOOTER_H / 2.0;

    let wifi = Rect::new(x, y, FOOTER_H, FOOTER_H);
    pill_bg(r, m, wifi, Fill::Glass);
    let on = m.wifi.current.is_some();
    glyph(r, Glyph::Wifi(if on { 3 } else { 0 }), x + FOOTER_H / 2.0, cy, 17.0, if on { WHITE } else { GREY });
    zones.push(Zone { rect: wifi, action: Action::OpenWifi });

    // Keep awake: click to switch it on (until turned off) or off.
    let a = &m.awake;
    let label = match a.mode {
        Mode::Until(_) => format!("Awake · {}", fmt_duration(a.remaining().unwrap_or_default())),
        _ => "Awake".to_string(),
    };
    let aw = 64.0 + label.chars().count() as f32 * 7.2;
    let awake = Rect::new(x + FOOTER_H + 10.0, y, aw, FOOTER_H);
    pill_bg(r, m, awake, Fill::Glass);
    let dx = awake.x + 22.0;
    if a.active() {
        r.circle(dx, cy, 10.0, alpha(ICE, 0.14));
        r.circle(dx, cy, 7.5, alpha(ICE, 0.3));
        r.circle(dx, cy, 5.0, ICE);
    } else {
        r.circle(dx, cy, 5.0, [1.0, 1.0, 1.0, 0.3]);
    }
    r.text(&label, Rect::new(awake.x + 38.0, y, aw - 46.0, FOOTER_H), &f.label, if a.active() { WHITE } else { GREY });
    let toggle = if a.active() { Preset::Off } else { Preset::Indefinite };
    zones.push(Zone { rect: awake, action: Action::Awake(toggle) });

    let more = Rect::new(x + w - 100.0, y, 100.0, FOOTER_H);
    pill_bg(r, m, more, Fill::Strong);
    r.text("More", Rect::new(more.x + 22.0, y, 50.0, FOOTER_H), &f.heading, WHITE);
    chevron(r, more.right() - 26.0, cy, 11.0, 1.0, WHITE);
    zones.push(Zone { rect: more, action: Action::OpenMore });
}

// ---------- more ----------

fn awake_status(a: &Awake) -> String {
    let screen = if a.screen { " · screen on" } else { "" };
    match a.mode {
        Mode::Off => format!("Off · PC sleeps as usual{screen}"),
        Mode::Indefinite => format!("On until you turn it off{screen}"),
        Mode::Until(_) => format!("On · {} left{screen}", fmt_duration(a.remaining().unwrap_or_default())),
    }
}

/// Wi-Fi, keep awake and shortcuts.
fn more(r: &Renderer, m: &Model, t: Rect, zones: &mut Vec<Zone>) {
    let f = &r.fonts;
    let x = t.x + PAD;
    let w = t.w - 2.0 * PAD;
    let mut y = t.y + 16.0;
    back_pill(r, m, x, y, "More", zones);
    y += TOP_BAR + 12.0;

    // Wi-Fi
    let wf = &m.wifi;
    let row = Rect::new(x, y, w, 64.0);
    card(r, m, row, 22.0, true);
    let (ix, iy) = (x + 34.0, y + 32.0);
    let on = wf.current.is_some();
    ice_badge(r, ix, iy, 22.0, on);
    glyph(r, Glyph::Wifi(if on { 3 } else { 0 }), ix, iy, 18.0, if on { NAVY } else { WHITE });
    let (name, sub) = match &wf.current {
        Some(ssid) => (ssid.clone(), "Connected"),
        None if wf.no_adapter => ("Wi-Fi".to_string(), "No Wi-Fi adapter"),
        None => ("Wi-Fi".to_string(), "Not connected"),
    };
    r.text(&name, Rect::new(x + 68.0, y + 10.0, w - 110.0, 24.0), &f.heading, WHITE);
    r.text(sub, Rect::new(x + 68.0, y + 34.0, w - 110.0, 20.0), &f.body, GREY);
    chevron(r, x + w - 26.0, iy, 12.0, 1.0, WHITE);
    zones.push(Zone { rect: row, action: Action::OpenWifi });
    y += 64.0 + 16.0;

    // Keep awake
    let a = &m.awake;
    r.text("Keep awake", Rect::new(x + 4.0, y, 140.0, 20.0), &f.label, WHITE);
    r.text(&awake_status(a), Rect::new(x + 140.0, y, w - 144.0, 20.0), &f.small_right, ICE);
    y += 20.0 + 10.0;
    let d = 46.0;
    let screen_w = 80.0;
    let divider = 26.0;
    let gap = (w - screen_w - divider - 5.0 * d) / 4.0;
    let timed = |mins: u32| matches!(a.mode, Mode::Until(_)) && a.preset == mins;
    let chips: [(&str, Action, bool); 5] = [
        ("Off", Action::Awake(Preset::Off), !a.active()),
        ("30m", Action::Awake(Preset::Minutes(30)), timed(30)),
        ("1h", Action::Awake(Preset::Minutes(60)), timed(60)),
        ("2h", Action::Awake(Preset::Minutes(120)), timed(120)),
        ("∞", Action::Awake(Preset::Indefinite), a.mode == Mode::Indefinite),
    ];
    for (i, (label, action, lit)) in chips.iter().enumerate() {
        let rect = Rect::new(x + i as f32 * (d + gap), y, d, d);
        chip(r, m, rect, label, *lit, *action, zones);
    }
    let lx = x + 5.0 * d + 4.0 * gap + divider / 2.0;
    r.polyline(&[(lx, y + 12.0), (lx, y + d - 12.0)], 1.5, [1.0, 1.0, 1.0, 0.2]);
    chip(r, m, Rect::new(x + w - screen_w, y, screen_w, d), "Screen", a.screen, Action::Screen, zones);
    y += d + 16.0;

    // Shortcuts
    let gap = 12.0;
    let tw = (w - 3.0 * gap) / 4.0;
    for (i, (label, uri, g)) in SHORTCUTS.iter().enumerate() {
        let rect = Rect::new(x + i as f32 * (tw + gap), y, tw, 66.0);
        tile(r, m, rect, label, *g);
        zones.push(Zone { rect, action: Action::OpenUri(uri) });
    }
}

/// Round sky-blue badge behind an icon (lit), or a frosted one (off).
fn ice_badge(r: &Renderer, cx: f32, cy: f32, rad: f32, lit: bool) {
    if lit {
        r.circle(cx, cy, rad + 5.0, alpha(ICE, 0.12));
        r.circle_linear(cx, cy, rad, (cx, cy - rad), (cx, cy + rad), &[(0.0, [0.66, 0.9, 1.0, 1.0]), (1.0, [0.42, 0.77, 0.97, 1.0])]);
    } else {
        r.circle(cx, cy, rad, [1.0, 1.0, 1.0, 0.12]);
    }
}

/// Keep-awake chip: a dark glass well, or crisp sky-blue glass with an inner glow when active.
fn chip(r: &Renderer, m: &Model, rect: Rect, label: &str, lit: bool, action: Action, zones: &mut Vec<Zone>) {
    let radius = rect.h / 2.0;
    if lit {
        pill_bg(r, m, rect, Fill::Glow(ICE));
    } else {
        pill_bg(r, m, rect, Fill::Dark);
        ripple(r, m, rect, radius, ICE);
    }
    let symbol = label == "∞";
    let font = if symbol { &r.fonts.symbol } else { &r.fonts.chip };
    let mut cell = rect;
    if symbol {
        cell.y -= 1.5;
    }
    let text = if lit { NAVY } else { WHITE };
    r.text(label, cell, font, text);
    zones.push(Zone { rect, action });
}

/// Shortcut capsule with a luminous ice-blue border that brightens and ripples on hover.
fn tile(r: &Renderer, m: &Model, rect: Rect, label: &str, g: Glyph) {
    let radius = 20.0;
    let hot = m.hot(rect);
    r.fill_rrect(rect, radius, [0.36, 0.56, 0.96, if hot { 0.17 } else { 0.1 }]);
    r.fill_rrect_linear(rect, radius, (rect.x, rect.y), (rect.x, rect.bottom()), &[(0.0, [1.0, 1.0, 1.0, 0.06]), (1.0, [1.0, 1.0, 1.0, 0.0])]);
    r.stroke_rrect(inset(rect, 0.6), radius - 0.6, 1.2, alpha(ICE, if hot { 0.8 } else { 0.3 }));
    ripple(r, m, rect, radius, ICE);
    glyph(r, g, rect.x + rect.w / 2.0, rect.y + 24.0, 18.0, WHITE);
    r.text(label, Rect::new(rect.x, rect.y + 40.0, rect.w, 18.0), &r.fonts.tile, WHITE);
}

// ---------- wi-fi ----------

fn wifi(r: &Renderer, m: &Model, t: Rect, zones: &mut Vec<Zone>) {
    let wf = &m.wifi;
    let f = &r.fonts;
    let x = t.x + PAD;
    let w = t.w - 2.0 * PAD;
    let mut y = t.y + 16.0;

    back_pill(r, m, x, y, "Wi-Fi", zones);
    let scan = Rect::new(x + w - 120.0, y, 120.0, TOP_BAR);
    pill_bg(r, m, scan, Fill::Glass);
    glyph(r, Glyph::Refresh, scan.x + 24.0, y + TOP_BAR / 2.0, 15.0, WHITE);
    r.text(if wf.scanning { "Scanning" } else { "Rescan" }, Rect::new(scan.x + 40.0, y, 76.0, TOP_BAR), &f.heading, WHITE);
    zones.push(Zone { rect: scan, action: Action::WifiScan });
    y += TOP_BAR + 12.0;

    if wifi_blocked(wf) {
        let line = match &wf.current {
            Some(ssid) => format!("Connected to {ssid}"),
            None => "Location services is off".to_string(),
        };
        r.text(&line, Rect::new(x + 4.0, y, w, 20.0), &f.label, WHITE);
        y += 22.0;
        r.text("Windows only shows nearby networks to apps while Location services is on.", Rect::new(x + 4.0, y + 2.0, w - 8.0, 38.0), &f.wrap, GREY);
        y += 42.0 + 6.0;
        let half = (w - 12.0) / 2.0;
        pill(r, m, Rect::new(x, y, half, 44.0), "Turn on Location", Fill::Glow(ICE), NAVY, Action::OpenUri("ms-settings:privacy-location"), zones);
        pill(r, m, Rect::new(x + half + 12.0, y, half, 44.0), "Windows list", Fill::Glass, WHITE, Action::OpenUri("ms-availablenetworks:"), zones);
        return;
    }

    if let Some(ssid) = &wf.current {
        let row = Rect::new(x, y, w, 70.0);
        card(r, m, row, 24.0, false);
        let (ix, iy) = (x + 36.0, y + 35.0);
        ice_badge(r, ix, iy, 23.0, true);
        glyph(r, Glyph::Wifi(3), ix, iy, 18.0, NAVY);
        r.text(ssid, Rect::new(x + 72.0, y + 12.0, w - 72.0 - 124.0, 24.0), &f.heading, WHITE);
        let secure = wf.networks.iter().any(|n| &n.ssid == ssid && n.secure);
        let mut sx = x + 72.0;
        if secure {
            glyph(r, Glyph::Lock, sx + 6.0, y + 47.0, 12.0, GREY);
            sx += 18.0;
        }
        r.text("Connected", Rect::new(sx, y + 37.0, 120.0, 20.0), &f.body, GREY);
        pill(r, m, Rect::new(x + w - 118.0, y + 15.0, 104.0, 40.0), "Disconnect", Fill::Dark, WHITE, Action::WifiDisconnect, zones);
        y += 70.0 + 10.0;
    }

    let others = other_networks(wf);
    if others.is_empty() {
        if wf.current.is_none() || !wf.status.is_empty() {
            let msg = if !wf.status.is_empty() {
                wf.status.as_str()
            } else if wf.scanning {
                "Looking for networks…"
            } else {
                "No other networks found"
            };
            r.text(msg, Rect::new(x + 4.0, y, w, 34.0), &f.body, GREY);
            y += 34.0;
        }
    } else {
        for i in others {
            let n = &wf.networks[i];
            let row = Rect::new(x, y + 1.0, w, NET_ROW - 2.0);
            if m.hot(row) {
                r.fill_rrect(row, 14.0, [1.0, 1.0, 1.0, 0.08]);
                ripple(r, m, row, 14.0, ICE);
            }
            let lit = ((n.bars as usize * 3) + 3) / 4;
            glyph(r, Glyph::Wifi(lit.min(3)), x + 20.0, y + NET_ROW / 2.0, 15.0, WHITE);
            r.text(&n.ssid, Rect::new(x + 44.0, y, w - 80.0, NET_ROW), &f.body, WHITE);
            if n.secure {
                glyph(r, Glyph::Lock, x + w - 18.0, y + NET_ROW / 2.0, 12.0, GREY);
            }
            zones.push(Zone { rect: row, action: Action::WifiConnect(i) });
            y += NET_ROW;
        }
        if !wf.status.is_empty() {
            r.text(&wf.status, Rect::new(x + 4.0, y + 3.0, w, 18.0), &f.small, GREY);
            y += 24.0;
        }
    }
    y += 6.0;
    let half = (w - 12.0) / 2.0;
    pill(r, m, Rect::new(x, y, half, 44.0), "Wi-Fi settings", Fill::Glass, WHITE, Action::OpenUri("ms-settings:network-wifi"), zones);
    pill(r, m, Rect::new(x + half + 12.0, y, half, 44.0), "Windows list", Fill::Glass, WHITE, Action::OpenUri("ms-availablenetworks:"), zones);
}

// ---------- Claude prompts ----------

fn claude_dot(r: &Renderer, cx: f32, cy: f32) {
    r.circle(cx, cy, 8.0, alpha(CLAUDE, 0.22));
    r.circle(cx, cy, 4.5, CLAUDE);
}

fn permission(r: &Renderer, m: &Model, t: Rect, zones: &mut Vec<Zone>) {
    let Some(p) = m.perms.front() else { return };
    let f = &r.fonts;
    let x = t.x + 22.0;
    let w = t.w - 44.0;
    let y = t.y + 18.0;
    claude_dot(r, x + 5.0, y + 9.0);
    let project = if p.project.is_empty() { String::new() } else { format!(" · {}", p.project) };
    r.text(&format!("Claude Code{project}"), Rect::new(x + 18.0, y, w - 110.0, 18.0), &f.small, SOFT);
    if m.perms.len() > 1 {
        r.text(&format!("+{} waiting", m.perms.len() - 1), Rect::new(x + w - 100.0, y, 100.0, 18.0), &f.small_right, GREY);
    }
    let tool = match p.tool.as_str() {
        "Bash" | "PowerShell" => "run a command".to_string(),
        "Edit" | "MultiEdit" => "edit a file".to_string(),
        "Write" => "write a file".to_string(),
        "Read" => "read a file".to_string(),
        "WebFetch" => "open a web page".to_string(),
        "WebSearch" => "search the web".to_string(),
        t if t.starts_with("mcp__") => format!("use {}", t.trim_start_matches("mcp__").replace("__", " › ")),
        t => format!("use {t}"),
    };
    r.text(&format!("Allow Claude to {tool}?"), Rect::new(x, y + 22.0, w, 26.0), &f.heading, WHITE);
    let mono = matches!(p.tool.as_str(), "Bash" | "PowerShell");
    r.text(&p.detail, Rect::new(x, y + 51.0, w, 36.0), if mono { &f.mono_wrap } else { &f.wrap }, GREY);

    let by = y + 100.0;
    pill(r, m, Rect::new(x, by, 96.0, 40.0), "Deny", Fill::Glass, WHITE, Action::Deny, zones);
    pill(r, m, Rect::new(x + 106.0, by, 124.0, 40.0), "In terminal", Fill::Glass, SOFT, Action::Terminal, zones);
    pill(r, m, Rect::new(x + w - 132.0, by, 132.0, 40.0), "Allow", Fill::Glow(CLAUDE), WHITE, Action::Allow, zones);
}

fn ask(r: &Renderer, m: &Model, t: Rect, zones: &mut Vec<Zone>) {
    let Some(a) = m.asks.front() else { return };
    let f = &r.fonts;
    let x = t.x + 22.0;
    let w = t.w - 44.0;
    let y = t.y + 18.0;
    r.text(&a.title, Rect::new(x, y, w, 26.0), &f.heading, WHITE);
    r.text(&a.text, Rect::new(x, y + 29.0, w, 36.0), &f.wrap, GREY);
    let by = y + 76.0;
    pill(r, m, Rect::new(x, by, 124.0, 40.0), "No", Fill::Glass, WHITE, Action::No, zones);
    pill(r, m, Rect::new(x + w - 124.0, by, 124.0, 40.0), "Yes", Fill::Glow(CLAUDE), WHITE, Action::Yes, zones);
}

fn notice(r: &Renderer, m: &Model, t: Rect, zones: &mut Vec<Zone>) {
    let Some(n) = &m.notice else { return };
    let f = &r.fonts;
    claude_dot(r, t.x + 24.0, t.y + 24.0);
    r.text(&n.title, Rect::new(t.x + 40.0, t.y + 11.0, t.w - 56.0, 22.0), &f.heading, WHITE);
    r.text(&n.text, Rect::new(t.x + 40.0, t.y + 34.0, t.w - 56.0, 20.0), &f.body, GREY);
    zones.push(Zone { rect: t, action: Action::Dismiss });
}

pub fn awake_label(a: &Awake) -> String {
    match a.mode {
        Mode::Off => "Off".into(),
        Mode::Indefinite => "On".into(),
        Mode::Until(_) => format!("{} left", fmt_duration(a.remaining().unwrap_or_default())),
    }
}

// ---------- icons ----------

#[derive(Clone, Copy, Debug)]
enum Glyph {
    /// Wi-Fi fan with this many of its three arcs lit.
    Wifi(usize),
    Bluetooth,
    Sound,
    Display,
    Sliders,
    Refresh,
    Lock,
    Note,
}

const STROKE: f32 = 1.8;

fn chevron(r: &Renderer, cx: f32, cy: f32, s: f32, dir: f32, c: Color) {
    let dx = dir * s * 0.25;
    r.polyline(&[(cx - dx, cy - s * 0.5), (cx + dx, cy), (cx - dx, cy + s * 0.5)], 2.0, c);
}

/// Line icon centred on (cx, cy), about `s` DIPs tall.
fn glyph(r: &Renderer, g: Glyph, cx: f32, cy: f32, s: f32, c: Color) {
    let u = s / 16.0;
    let p = |x: f32, y: f32| (cx + x * u, cy + y * u);
    match g {
        Glyph::Wifi(lit) => {
            let dot = cy + s * 0.38;
            let faint = alpha(c, c[3] * 0.3);
            r.circle(cx, dot, s * 0.09, c);
            for (i, k) in [0.38f32, 0.66, 0.94].iter().enumerate() {
                r.arc_deg(cx, dot, s * k, -45.0, 90.0, s * 0.11, if i < lit { c } else { faint });
            }
        }
        Glyph::Bluetooth => {
            r.polyline(&[p(-4.5, -4.0), p(4.0, 4.0), p(0.0, 8.0), p(0.0, -8.0), p(4.0, -4.0), p(-4.5, 4.0)], STROKE, c);
        }
        Glyph::Sound => {
            r.polyline(&[p(-7.5, -2.5), p(-4.0, -2.5), p(0.5, -6.5), p(0.5, 6.5), p(-4.0, 2.5), p(-7.5, 2.5), p(-7.5, -2.5)], STROKE, c);
            r.arc_deg(cx + 1.0 * u, cy, 4.0 * u, 50.0, 80.0, STROKE, c);
            r.arc_deg(cx + 1.0 * u, cy, 7.5 * u, 45.0, 90.0, STROKE, c);
        }
        Glyph::Display => {
            r.stroke_rrect(Rect::new(cx - 8.5 * u, cy - 7.5 * u, 17.0 * u, 12.0 * u), 2.0 * u, STROKE, c);
            r.polyline(&[p(0.0, 4.5), p(0.0, 8.0)], STROKE, c);
            r.polyline(&[p(-4.5, 8.0), p(4.5, 8.0)], STROKE, c);
        }
        Glyph::Sliders => {
            r.polyline(&[p(-8.0, -3.5), p(0.5, -3.5)], STROKE, c);
            r.polyline(&[p(5.5, -3.5), p(8.0, -3.5)], STROKE, c);
            r.ring(cx + 3.0 * u, cy - 3.5 * u, 2.5 * u, STROKE, c);
            r.polyline(&[p(-8.0, 3.5), p(-5.5, 3.5)], STROKE, c);
            r.polyline(&[p(-0.5, 3.5), p(8.0, 3.5)], STROKE, c);
            r.ring(cx - 3.0 * u, cy + 3.5 * u, 2.5 * u, STROKE, c);
        }
        Glyph::Refresh => {
            let rad = s * 0.42;
            r.arc_deg(cx, cy, rad, 40.0, 290.0, 2.0, c);
            // Arrowhead at the end of the arc (330°), pointing along it.
            let a = 330f32.to_radians();
            let (ex, ey) = (cx + rad * a.sin(), cy - rad * a.cos());
            let (tx, ty) = (a.cos(), a.sin());
            let (nx, ny) = (a.sin(), -a.cos());
            let k = s * 0.2;
            r.polygon(&[(ex + tx * k * 1.2, ey + ty * k * 1.2), (ex + nx * k - tx * k * 0.4, ey + ny * k - ty * k * 0.4), (ex - nx * k - tx * k * 0.4, ey - ny * k - ty * k * 0.4)], c);
        }
        Glyph::Lock => {
            r.stroke_rrect(Rect::new(cx - 5.0 * u, cy - 1.0 * u, 10.0 * u, 8.0 * u), 2.0 * u, 1.5, c);
            r.arc_deg(cx, cy - 1.0 * u, 3.2 * u, -90.0, 180.0, 1.5, c);
        }
        Glyph::Note => {
            let w = s / 10.0;
            r.ring(cx - 4.5 * u, cy + 5.0 * u, 2.8 * u, w, c);
            r.ring(cx + 5.0 * u, cy + 3.0 * u, 2.8 * u, w, c);
            r.polyline(&[p(-1.7, 5.0), p(-1.7, -6.5), p(7.8, -8.5), p(7.8, 3.0)], w, c);
        }
    }
}
