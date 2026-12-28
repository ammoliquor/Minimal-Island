#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Island: a lightweight Dynamic Island for Windows.
//! Native Win32 + Direct2D + DirectComposition: no WebView, no runtime, nothing drawn while idle.

mod awake;
mod bridge;
mod hooks;
mod media;
mod render;
mod settings;
mod spring;
mod state;
mod tray;
mod usage;
mod util;
mod view;
mod wifi;

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, ScreenToClient};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Shell::{QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use awake::{Awake, Mode};
use media::{Cmd, Media};
use render::{Rect, Renderer};
use settings::{Settings, unix_now};
use spring::Spring;
use state::*;
use tray::{Tray, WM_APP_TRAY};
use view::{Action, Model, Preset, TOP, Theme, View, WIN_H, WIN_W, Zone};
use usage::{Usage, UsageWatch};
use wifi::{Wifi, WifiState};

const TIMER_ANIM: usize = 1;
const TIMER_COLLAPSE: usize = 2;
const TIMER_TICK: usize = 3;
const TIMER_AWAKE: usize = 4;
const TIMER_NOTICE: usize = 5;
const TIMER_FULLSCREEN: usize = 6;

const WM_APP_FOREGROUND: u32 = WM_APP + 3;

const ID_AWAKE_OFF: usize = 10;
const ID_AWAKE_PRESET: usize = 11; // 11..=16
const ID_AWAKE_INDEFINITE: usize = 19;
const ID_SCREEN: usize = 20;
const ID_CLAUDE: usize = 30;
const ID_AUTOSTART: usize = 40;
const ID_FOLDER: usize = 41;
const ID_QUIT: usize = 99;

const PRESETS: [(u32, PCWSTR); 6] = [
    (15, w!("15 minutes")),
    (30, w!("30 minutes")),
    (60, w!("1 hour")),
    (120, w!("2 hours")),
    (240, w!("4 hours")),
    (480, w!("8 hours")),
];

static WINDOW: AtomicIsize = AtomicIsize::new(0);

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

struct App {
    hwnd: HWND,
    renderer: Option<Renderer>,
    dpi: u32,
    scale: f32,
    /// Screen position of the swap chain's top-left corner.
    origin: POINT,
    /// The part of the swap chain the window currently covers (pixels).
    sub: RECT,
    model: Model,
    rx: Receiver<Event>,
    media: Media,
    wifi: Wifi,
    usage: UsageWatch,
    tray: Tray,
    taskbar_created: u32,
    settings: Settings,
    w: Spring,
    h: Spring,
    last_frame: Instant,
    animating: bool,
    ticking: bool,
    zones: Vec<Zone>,
    /// Current glass tint, easing toward the view's tint.
    theme: Theme,
    /// The control under the mouse (its rectangle), to redraw only when that changes.
    hover: Option<Rect>,
    /// Watching the mouse while expanded (TIMER_COLLAPSE runs).
    watching: bool,
    /// No auto-collapse before this (e.g. opened from the tray, mouse still far away).
    grace_until: Instant,
    user_open: bool,
    /// Which page of the expanded island is showing.
    page: View,
    /// The mouse has been inside since the last page change (a page that shrank may leave it outside).
    armed: bool,
    /// When the current page was opened.
    page_since: Instant,
    fullscreen: bool,
}

fn main() {
    unsafe {
        let _instance = CreateMutexW(None, true, w!("Local\\IslandOverlaySingleInstance"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return;
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    if let Err(e) = run() {
        util::log(&format!("fatal: {e}"));
    }
}

fn run() -> windows::core::Result<()> {
    unsafe {
        let hinst = GetModuleHandleW(None)?;
        let class = w!("IslandOverlay");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
            class,
            w!("Island"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinst.into()),
            None,
        )?;
        WINDOW.store(hwnd.0 as isize, Ordering::Relaxed);

        let (tx, rx) = mpsc::channel();
        let notifier = Notifier::new(tx, hwnd);
        bridge::start(util::ensure_token(), notifier.clone());
        let media = Media::start(notifier.clone());
        let wifi = Wifi::start(notifier.clone());
        let usage = UsageWatch::start(notifier);
        let tray = Tray::new(hwnd);

        let settings = Settings::load();
        let mut awake = Awake::new(settings.keep_screen_on);
        match settings.awake.as_str() {
            "on" => awake.set(Mode::Indefinite, 0),
            "until" if settings.awake_until > unix_now() + 5 => {
                let left = Duration::from_secs(settings.awake_until - unix_now());
                awake.set(Mode::Until(Instant::now() + left), settings.awake_preset);
            }
            _ => {}
        }

        let model = Model {
            media: None,
            art: None,
            sessions: HashMap::new(),
            progress: Vec::new(),
            perms: VecDeque::new(),
            asks: VecDeque::new(),
            notice: None,
            awake,
            wifi: WifiState::default(),
            usage: Usage::default(),
            pointer: None,
            hover_since: Instant::now(),
            hover_from: (0.0, 0.0),
        };
        let theme = view::theme(View::Compact, &model);
        let mut app = App {
            hwnd,
            renderer: None,
            dpi: 0,
            scale: 1.0,
            origin: POINT::default(),
            sub: RECT::default(),
            model,
            rx,
            media,
            wifi,
            usage,
            tray,
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
            settings,
            w: Spring::new(150.0),
            h: Spring::new(34.0),
            last_frame: Instant::now(),
            animating: false,
            ticking: false,
            zones: Vec::new(),
            theme,
            hover: None,
            watching: false,
            grace_until: Instant::now(),
            user_open: false,
            page: View::Home,
            armed: false,
            page_since: Instant::now(),
            fullscreen: false,
        };
        app.place();
        app.schedule_awake_timer();
        app.check_fullscreen();
        app.invalidate();
        SetTimer(Some(hwnd), TIMER_FULLSCREEN, 3000, None);
        let _hook = SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(on_foreground), 0, 0, WINEVENT_OUTOFCONTEXT);
        APP.with_borrow_mut(|a| *a = Some(app));

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

unsafe extern "system" fn on_foreground(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    let hwnd = HWND(WINDOW.load(Ordering::Relaxed) as *mut _);
    unsafe {
        let _ = PostMessageW(Some(hwnd), WM_APP_FOREGROUND, WPARAM(0), LPARAM(0));
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(3); // MA_NOACTIVATE: clicking the island never steals focus
    }
    // Messages sent while the app is busy (e.g. by SetWindowPos inside a handler) go to the default handler.
    let handled = APP.with(|cell| {
        let mut guard = cell.try_borrow_mut().ok()?;
        guard.as_mut()?.handle(msg, wp, lp)
    });
    match handled {
        Some(r) => r,
        None => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn lparam_point(lp: LPARAM) -> (i32, i32) {
    ((lp.0 & 0xffff) as i16 as i32, ((lp.0 >> 16) & 0xffff) as i16 as i32)
}

impl App {
    fn handle(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_APP_EVENT => self.drain(),
            WM_TIMER => self.on_timer(wp.0),
            WM_LBUTTONUP => {
                let (x, y) = lparam_point(lp);
                self.on_click(x, y);
            }
            WM_MOUSEMOVE => {
                let (x, y) = lparam_point(lp);
                self.on_move(x, y);
            }
            WM_RBUTTONUP => self.show_menu(),
            WM_SETCURSOR => {
                self.update_cursor();
                return Some(LRESULT(1));
            }
            WM_APP_TRAY => match (lp.0 & 0xffff) as u32 {
                WM_RBUTTONUP | WM_CONTEXTMENU => self.show_menu(),
                WM_LBUTTONUP => {
                    if self.user_open {
                        self.close();
                    } else {
                        self.open_home();
                        // Opened from the tray: the mouse is far away, give it time to arrive.
                        self.grace_until = Instant::now() + Duration::from_millis(1500);
                    }
                    self.invalidate();
                }
                _ => {}
            },
            WM_APP_FOREGROUND => self.check_fullscreen(),
            WM_DISPLAYCHANGE | WM_DPICHANGED => {
                self.place();
                self.invalidate();
            }
            WM_DESTROY => unsafe { PostQuitMessage(0) },
            m if m == self.taskbar_created && m != 0 => self.tray.add(),
            _ => return None,
        }
        Some(LRESULT(0))
    }

    // ---------- drawing ----------

    fn view(&self) -> View {
        if !self.model.perms.is_empty() {
            View::Permission
        } else if !self.model.asks.is_empty() {
            View::Ask
        } else if self.user_open {
            self.page
        } else if self.model.notice.is_some() {
            View::Notice
        } else {
            View::Compact
        }
    }

    fn invalidate(&mut self) {
        if !self.animating {
            self.last_frame = Instant::now() - Duration::from_millis(16);
        }
        self.frame();
    }

    fn frame(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last_frame).as_secs_f32();
        self.last_frame = now;
        let view = self.view();
        let t = view::target_rect(view, &self.model);
        self.w.target = t.w;
        self.h.target = t.h;
        self.w.step(dt);
        self.h.step(dt);
        let tint = view::theme(view, &self.model);
        let tinted = self.theme.approach(&tint, dt);
        self.render(view, t);

        let settled = self.w.settled() && self.h.settled() && tinted && !self.model.hover_animating();
        unsafe {
            if settled && self.animating {
                let _ = KillTimer(Some(self.hwnd), TIMER_ANIM);
                self.animating = false;
            } else if !settled && !self.animating {
                SetTimer(Some(self.hwnd), TIMER_ANIM, 8, None);
                self.animating = true;
            }
            // Redraw once a second only while something on screen counts (track time, keep-awake countdown).
            let tick = matches!(view, View::Home | View::More) && self.model.ticking();
            if tick != self.ticking {
                if tick {
                    SetTimer(Some(self.hwnd), TIMER_TICK, 1000, None);
                } else {
                    let _ = KillTimer(Some(self.hwnd), TIMER_TICK);
                }
                self.ticking = tick;
            }
            // While expanded, check the mouse every 60 ms and fold up as soon as it leaves.
            // (Polling only while open: WM_MOUSELEAVE can be lost, e.g. while a menu is open.)
            let watch = !matches!(view, View::Compact | View::Notice);
            if watch != self.watching {
                if watch {
                    SetTimer(Some(self.hwnd), TIMER_COLLAPSE, 60, None);
                } else {
                    let _ = KillTimer(Some(self.hwnd), TIMER_COLLAPSE);
                }
                self.watching = watch;
            }
        }
    }

    fn render(&mut self, view: View, t: Rect) {
        if self.renderer.is_none() {
            self.place();
        }
        let pill = Rect::new((WIN_W - self.w.value) / 2.0, TOP, self.w.value, self.h.value);
        let alpha = (1.0 - ((self.w.value - t.w).abs() + (self.h.value - t.h).abs()) / 70.0).clamp(0.0, 1.0);
        self.zones.clear();
        let ok = match &self.renderer {
            Some(r) => {
                r.begin();
                view::draw(r, &self.model, view, pill, t, alpha, &self.theme, &mut self.zones);
                r.end().is_ok()
            }
            None => return,
        };
        if !ok {
            util::log("graphics device lost; recreating");
            self.renderer = None;
            self.model.art = None;
            return;
        }
        let s = self.scale;
        let sub = RECT {
            left: (pill.x * s).floor() as i32,
            top: (pill.y * s).floor() as i32,
            right: (pill.right() * s).ceil() as i32,
            bottom: (pill.bottom() * s).ceil() as i32,
        };
        let show = !self.fullscreen || view.forced();
        unsafe {
            let flags = SWP_NOACTIVATE | if show { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                self.origin.x + sub.left,
                self.origin.y + sub.top,
                sub.right - sub.left,
                sub.bottom - sub.top,
                flags,
            );
        }
        if let Some(r) = &self.renderer {
            let _ = r.set_offset(-sub.left as f32, -sub.top as f32);
        }
        self.sub = sub;
    }

    /// Positions the island at the top centre of the primary monitor; (re)creates the renderer on DPI changes.
    fn place(&mut self) {
        unsafe {
            let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(mon, &mut mi);
            let (mut dx, mut dy) = (96u32, 96u32);
            let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            let scale = dx as f32 / 96.0;
            let ww = (WIN_W * scale).round() as i32;
            let wh = (WIN_H * scale).round() as i32;
            let m = mi.rcMonitor;
            self.origin = POINT { x: m.left + (m.right - m.left - ww) / 2, y: m.top };
            if self.renderer.is_none() || dx != self.dpi {
                self.renderer = None; // release the old composition target first
                match Renderer::new(self.hwnd, ww as u32, wh as u32, dx as f32) {
                    Ok(r) => self.renderer = Some(r),
                    Err(e) => util::log(&format!("renderer: {e}")),
                }
                self.dpi = dx;
                self.scale = scale;
                self.model.art = None;
                self.sync_art();
            }
        }
    }

    fn sync_art(&mut self) {
        let Some(md) = &self.model.media else {
            self.model.art = None;
            return;
        };
        let Some(bytes) = &md.art else {
            self.model.art = None;
            return;
        };
        if self.model.art.as_ref().is_some_and(|(id, _)| *id == md.art_id) {
            return;
        }
        self.model.art = self.renderer.as_ref().and_then(|r| r.decode(bytes).ok()).map(|img| (md.art_id, img));
    }

    // ---------- input ----------

    fn to_dip(&self, x: i32, y: i32) -> (f32, f32) {
        ((x + self.sub.left) as f32 / self.scale, (y + self.sub.top) as f32 / self.scale)
    }

    fn zone_at(&self, x: f32, y: f32) -> Option<Action> {
        self.zones.iter().rev().find(|z| z.rect.contains(x, y)).map(|z| z.action)
    }

    fn update_cursor(&self) {
        unsafe {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = ScreenToClient(self.hwnd, &mut pt);
            let (x, y) = self.to_dip(pt.x, pt.y);
            let id = if self.zone_at(x, y).is_some() { IDC_HAND } else { IDC_ARROW };
            if let Ok(c) = LoadCursorW(None, id) {
                SetCursor(Some(c));
            }
        }
    }

    fn mouse_inside(&self) -> bool {
        unsafe {
            let mut pt = POINT::default();
            let mut rc = RECT::default();
            GetCursorPos(&mut pt).is_ok()
                && GetWindowRect(self.hwnd, &mut rc).is_ok()
                && pt.x >= rc.left - 2
                && pt.x < rc.right + 2
                && pt.y >= rc.top - 2
                && pt.y < rc.bottom + 2
        }
    }

    /// Tracks the control under the mouse for hover highlights; redraws only when it changes.
    fn on_move(&mut self, x: i32, y: i32) {
        let (dx, dy) = self.to_dip(x, y);
        self.model.pointer = Some((dx, dy));
        let hit = self.zones.iter().rev().find(|z| z.rect.contains(dx, dy)).map(|z| z.rect);
        if hit != self.hover {
            self.hover = hit;
            self.model.hover_since = Instant::now();
            self.model.hover_from = (dx, dy);
            if self.view() != View::Compact {
                self.invalidate();
            }
        }
    }

    fn on_click(&mut self, x: i32, y: i32) {
        let (dx, dy) = self.to_dip(x, y);
        if let Some(action) = self.zone_at(dx, dy) {
            self.act(action, dx);
        }
        self.invalidate();
    }

    fn set_page(&mut self, page: View) {
        self.page = page;
        self.armed = false;
        self.page_since = Instant::now();
    }

    fn open_home(&mut self) {
        self.user_open = true;
        self.set_page(View::Home);
        self.wifi.send(wifi::Cmd::Status);
        self.usage.refresh();
    }

    fn close(&mut self) {
        self.user_open = false;
        self.page = View::Home;
    }

    fn act(&mut self, action: Action, px: f32) {
        match action {
            Action::Expand => self.open_home(),
            Action::OpenMedia => {
                if let Some(md) = &self.model.media {
                    util::open_app(&md.app, &md.title);
                }
                self.close();
            }
            Action::OpenWifi => {
                self.set_page(View::Wifi);
                self.wifi.send(wifi::Cmd::Scan);
            }
            Action::OpenMore => self.set_page(View::More),
            Action::Back => {
                let back = if self.page == View::Wifi { View::More } else { View::Home };
                self.set_page(back);
            }
            Action::WifiScan => self.wifi.send(wifi::Cmd::Scan),
            Action::WifiConnect(i) => {
                if let Some(n) = self.model.wifi.networks.get(i) {
                    self.wifi.send(wifi::Cmd::Connect(n.ssid.clone()));
                }
            }
            Action::WifiDisconnect => self.wifi.send(wifi::Cmd::Disconnect),
            Action::OpenUri(uri) => {
                util::shell_open(uri, "");
                self.close();
            }
            Action::Toggle => {
                self.media.send(Cmd::Toggle);
                if let Some(md) = &mut self.model.media {
                    md.position = md.position_now();
                    md.at = Instant::now();
                    md.playing = !md.playing;
                }
            }
            Action::Next => self.media.send(Cmd::Next),
            Action::Prev => self.media.send(Cmd::Prev),
            Action::Seek { x, w } => {
                if let Some(md) = &mut self.model.media {
                    let sec = ((px - x) / w).clamp(0.0, 1.0) as f64 * md.duration;
                    self.media.send(Cmd::Seek(sec));
                    md.position = sec;
                    md.at = Instant::now();
                }
            }
            Action::Allow | Action::Deny | Action::Terminal => {
                if let Some(p) = self.model.perms.pop_front() {
                    let d = match action {
                        Action::Allow => Decision::Allow,
                        Action::Deny => Decision::Deny,
                        _ => Decision::Terminal,
                    };
                    let _ = p.reply.send(d);
                }
            }
            Action::Yes | Action::No => {
                if let Some(a) = self.model.asks.pop_front() {
                    let _ = a.reply.send(matches!(action, Action::Yes));
                }
            }
            Action::Awake(p) => self.set_awake(p),
            Action::Screen => {
                let on = !self.model.awake.screen;
                self.model.awake.set_screen(on);
                self.save_awake();
            }
            Action::Dismiss => {
                self.model.notice = None;
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), TIMER_NOTICE);
                }
            }
        }
    }

    // ---------- timers ----------

    fn on_timer(&mut self, id: usize) {
        match id {
            TIMER_ANIM => self.frame(),
            TIMER_TICK => self.invalidate(),
            TIMER_COLLAPSE => {
                // A page that got smaller can leave the mouse outside: wait until it has been back inside once
                // (or 3 s) before folding up on leave.
                if self.mouse_inside() {
                    self.armed = true;
                } else {
                    // The mouse left: drop any hover highlight.
                    let mut redraw = self.model.pointer.take().is_some();
                    self.hover = None;
                    if matches!(self.view(), View::Home | View::Wifi | View::More)
                        && Instant::now() >= self.grace_until
                        && (self.armed || self.page_since.elapsed() >= Duration::from_secs(3))
                    {
                        self.close();
                        redraw = true;
                    }
                    if redraw {
                        self.invalidate();
                    }
                }
            }
            TIMER_NOTICE => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), TIMER_NOTICE);
                }
                self.model.notice = None;
                self.invalidate();
            }
            TIMER_AWAKE => {
                if self.model.awake.remaining().is_some_and(|d| d.is_zero()) {
                    self.model.awake.set(Mode::Off, 0);
                    self.save_awake();
                    self.notify("Keep awake ended", "Your PC can sleep normally again", 5000);
                }
                self.schedule_awake_timer();
                self.invalidate();
            }
            TIMER_FULLSCREEN => self.check_fullscreen(),
            _ => {}
        }
    }

    fn check_fullscreen(&mut self) {
        let fs = unsafe { SHQueryUserNotificationState() }
            .is_ok_and(|s| s == QUNS_BUSY || s == QUNS_RUNNING_D3D_FULL_SCREEN || s == QUNS_PRESENTATION_MODE);
        if fs != self.fullscreen {
            self.fullscreen = fs;
            self.invalidate();
        } else if !fs {
            // Stay above other topmost windows that came up since.
            unsafe {
                let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }

    fn notify(&mut self, title: &str, text: &str, ms: u32) {
        self.model.notice = Some(Notice { title: title.to_string(), text: text.to_string() });
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_NOTICE, ms, None);
        }
    }

    // ---------- keep awake ----------

    fn set_awake(&mut self, p: Preset) {
        match p {
            Preset::Off => self.model.awake.set(Mode::Off, 0),
            Preset::Minutes(n) => self.model.awake.set(Mode::Until(Instant::now() + Duration::from_secs(n as u64 * 60)), n),
            Preset::Indefinite => self.model.awake.set(Mode::Indefinite, 0),
        }
        self.save_awake();
        self.schedule_awake_timer();
    }

    fn save_awake(&mut self) {
        let a = &self.model.awake;
        self.settings.keep_screen_on = a.screen;
        self.settings.awake_preset = a.preset;
        match a.mode {
            Mode::Off => self.settings.awake = "off".into(),
            Mode::Indefinite => self.settings.awake = "on".into(),
            Mode::Until(_) => {
                self.settings.awake = "until".into();
                self.settings.awake_until = unix_now() + a.remaining().unwrap_or_default().as_secs();
            }
        }
        self.settings.save();
    }

    fn schedule_awake_timer(&self) {
        unsafe {
            match self.model.awake.remaining() {
                Some(left) => {
                    SetTimer(Some(self.hwnd), TIMER_AWAKE, (left.as_millis() as u64).clamp(250, 0x7fff_ffff) as u32, None);
                }
                None => {
                    let _ = KillTimer(Some(self.hwnd), TIMER_AWAKE);
                }
            }
        }
    }

    // ---------- events from other threads ----------

    fn drain(&mut self) {
        let mut media_changed = false;
        while let Ok(e) = self.rx.try_recv() {
            match e {
                Event::Media(m) => {
                    self.model.media = m;
                    media_changed = true;
                }
                Event::Permission(p) => self.model.perms.push_back(p),
                Event::PermissionGone(id) => self.model.perms.retain(|p| p.id != id),
                Event::Ask(a) => self.model.asks.push_back(a),
                Event::AskGone(id) => self.model.asks.retain(|a| a.id != id),
                Event::Agent(a) => self.on_agent(a),
                Event::Progress { id, title, value, text, done } => {
                    let pos = self.model.progress.iter().position(|p| p.id == id);
                    if done {
                        if let Some(i) = pos {
                            let item = self.model.progress.remove(i);
                            let name = if title.is_empty() { item.title } else { title };
                            self.notify("Done", &name, 3000);
                        }
                    } else if let Some(i) = pos {
                        let p = &mut self.model.progress[i];
                        if !title.is_empty() {
                            p.title = title;
                        }
                        p.value = value;
                        p.text = text;
                    } else {
                        self.model.progress.push(ProgressItem { id, title, value, text });
                    }
                }
                Event::Notify { title, text } => self.notify(&title, &text, 5000),
                Event::Wifi(state) => self.model.wifi = state,
                Event::Usage(u) => self.model.usage = u,
                Event::Awake { req, screen } => {
                    if let Some(s) = screen {
                        self.model.awake.screen = s;
                    }
                    match req {
                        AwakeReq::Off => self.set_awake(Preset::Off),
                        AwakeReq::On => self.set_awake(Preset::Indefinite),
                        AwakeReq::For(n) => self.set_awake(Preset::Minutes(n)),
                    }
                }
            }
        }
        if media_changed {
            self.sync_art();
        }
        self.invalidate();
    }

    fn on_agent(&mut self, ev: AgentEvent) {
        let perms_waiting = !self.model.perms.is_empty();
        let key = if ev.session.is_empty() { ev.project.clone() } else { ev.session.clone() };
        let s = self.model.sessions.entry(key).or_insert_with(|| Session::new(ev.project.clone()));
        if !ev.project.is_empty() {
            s.project = ev.project.clone();
        }
        s.updated = Instant::now();
        let mut notice = None;
        match ev.kind {
            AgentKind::Prompt => {
                s.working = true;
                s.step = "Thinking…".into();
                if s.all_done() {
                    s.todos = None;
                    s.tasks.clear();
                }
            }
            AgentKind::Step(text) => {
                s.working = true;
                s.step = text;
            }
            AgentKind::Todos { done, total, current } => {
                s.working = true;
                s.todos = Some((done, total, current));
            }
            AgentKind::TaskCreated { id, subject } => {
                let id = if id.is_empty() { (s.tasks.len() + 1).to_string() } else { id };
                s.tasks.push((id, subject, "pending".into()));
            }
            AgentKind::TaskUpdated { id, status } => {
                if let Some(t) = s.tasks.iter_mut().find(|t| t.0 == id) {
                    t.2 = status;
                }
            }
            AgentKind::Stop(msg) => {
                self.usage.refresh();
                s.working = false;
                s.step.clear();
                let text = if msg.is_empty() { "Ready for your next prompt".to_string() } else { msg };
                notice = Some((format!("Claude finished · {}", s.project), text));
            }
            AgentKind::Notify(msg) => {
                // Permission prompts already have their own card.
                if !perms_waiting && !msg.to_lowercase().contains("permission") {
                    notice = Some((format!("Claude Code · {}", s.project), msg));
                }
            }
        }
        self.model.sessions.retain(|_, s| s.working || s.updated.elapsed() < Duration::from_secs(1800));
        if let Some((title, text)) = notice {
            self.notify(&title, &text, 5000);
        }
    }

    // ---------- menu ----------

    fn show_menu(&mut self) {
        let cmd = unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let Ok(sub) = CreatePopupMenu() else { return };
            let a = &self.model.awake;
            let check = |on: bool| if on { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(sub, MF_STRING | check(!a.active()), ID_AWAKE_OFF, w!("Off"));
            for (i, (mins, label)) in PRESETS.iter().enumerate() {
                let on = matches!(a.mode, Mode::Until(_)) && a.preset == *mins;
                let _ = AppendMenuW(sub, MF_STRING | check(on), ID_AWAKE_PRESET + i, *label);
            }
            let _ = AppendMenuW(sub, MF_STRING | check(a.mode == Mode::Indefinite), ID_AWAKE_INDEFINITE, w!("Indefinitely"));
            let _ = AppendMenuW(sub, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(sub, MF_STRING | check(a.screen), ID_SCREEN, w!("Keep screen on"));
            let title = util::wide(&format!("Keep awake ({})", view::awake_label(a)));
            let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, PCWSTR(title.as_ptr()));
            let _ = AppendMenuW(menu, MF_STRING | check(hooks::is_connected()), ID_CLAUDE, w!("Claude Code approvals"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING | check(util::autostart_enabled()), ID_AUTOSTART, w!("Start with Windows"));
            let _ = AppendMenuW(menu, MF_STRING, ID_FOLDER, w!("Open data folder"));
            let _ = AppendMenuW(menu, MF_STRING, ID_QUIT, w!("Quit Island"));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, pt.x, pt.y, None, self.hwnd, None);
            let _ = PostMessageW(Some(self.hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            cmd.0 as usize
        };
        self.on_menu(cmd);
        // Events that arrived while the menu was open were not handled yet.
        self.drain();
    }

    fn on_menu(&mut self, id: usize) {
        match id {
            ID_AWAKE_OFF => self.set_awake(Preset::Off),
            ID_AWAKE_INDEFINITE => self.set_awake(Preset::Indefinite),
            i if (ID_AWAKE_PRESET..ID_AWAKE_PRESET + PRESETS.len()).contains(&i) => {
                self.set_awake(Preset::Minutes(PRESETS[i - ID_AWAKE_PRESET].0));
            }
            ID_SCREEN => {
                let on = !self.model.awake.screen;
                self.model.awake.set_screen(on);
                self.save_awake();
            }
            ID_CLAUDE => {
                let result = if hooks::is_connected() {
                    hooks::disconnect().map(|_| "Disconnected. Claude Code asks in the terminal again.")
                } else {
                    hooks::connect().map(|_| "Connected. New Claude Code sessions will use Island.")
                };
                match result {
                    Ok(msg) => self.notify("Claude Code", msg, 5000),
                    Err(e) => self.notify("Couldn't change Claude Code settings", &e, 8000),
                }
            }
            ID_AUTOSTART => util::set_autostart(!util::autostart_enabled()),
            ID_FOLDER => util::shell_open(&island::paths::data_dir().to_string_lossy(), ""),
            ID_QUIT => {
                self.save_awake();
                self.tray.remove();
                // Pending requests are dropped: their hooks answer "ask in the terminal".
                self.model.perms.clear();
                self.model.asks.clear();
                unsafe { PostQuitMessage(0) };
            }
            _ => {}
        }
    }
}
