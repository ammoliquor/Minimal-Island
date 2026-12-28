//! Data that background threads send to the UI thread, and the UI's model of agent sessions.

use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::Instant;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// Posted to the window when events are waiting in the channel.
pub const WM_APP_EVENT: u32 = WM_APP + 1;

pub enum Decision {
    Allow,
    Deny,
    Terminal,
}

#[derive(Clone)]
pub struct MediaInfo {
    pub title: String,
    pub artist: String,
    /// SourceAppUserModelId of the player.
    pub app: String,
    pub playing: bool,
    /// Seconds into the track when `at` was taken.
    pub position: f64,
    pub duration: f64,
    pub at: Instant,
    pub art: Option<Arc<Vec<u8>>>,
    /// Changes whenever `art` holds a different picture.
    pub art_id: u64,
}

impl MediaInfo {
    pub fn position_now(&self) -> f64 {
        let p = if self.playing { self.position + self.at.elapsed().as_secs_f64() } else { self.position };
        if self.duration > 0.0 { p.clamp(0.0, self.duration) } else { p.max(0.0) }
    }
}

pub struct PermReq {
    pub id: u64,
    pub project: String,
    pub tool: String,
    pub detail: String,
    pub reply: Sender<Decision>,
}

pub struct AskReq {
    pub id: u64,
    pub title: String,
    pub text: String,
    pub reply: Sender<bool>,
}

pub enum AgentKind {
    Prompt,
    Step(String),
    Todos { done: u32, total: u32, current: String },
    TaskCreated { id: String, subject: String },
    TaskUpdated { id: String, status: String },
    Stop(String),
    Notify(String),
}

pub struct AgentEvent {
    pub session: String,
    pub project: String,
    pub kind: AgentKind,
}

pub enum AwakeReq {
    Off,
    On,
    For(u32),
}

pub enum Event {
    Media(Option<MediaInfo>),
    Permission(PermReq),
    PermissionGone(u64),
    Ask(AskReq),
    AskGone(u64),
    Agent(AgentEvent),
    Progress { id: String, title: String, value: Option<f32>, text: String, done: bool },
    Notify { title: String, text: String },
    Awake { req: AwakeReq, screen: Option<bool> },
    Wifi(crate::wifi::WifiState),
    Usage(crate::usage::Usage),
}

/// Sends events to the UI thread and wakes it.
#[derive(Clone)]
pub struct Notifier {
    tx: Sender<Event>,
    hwnd: isize,
}

impl Notifier {
    pub fn new(tx: Sender<Event>, hwnd: HWND) -> Self {
        Self { tx, hwnd: hwnd.0 as isize }
    }

    pub fn send(&self, e: Event) {
        if self.tx.send(e).is_ok() {
            unsafe {
                let _ = PostMessageW(Some(HWND(self.hwnd as *mut _)), WM_APP_EVENT, WPARAM(0), LPARAM(0));
            }
        }
    }
}

pub struct Session {
    pub project: String,
    pub step: String,
    pub working: bool,
    pub todos: Option<(u32, u32, String)>,
    /// Claude Code's newer task tools: (id, subject, status).
    pub tasks: Vec<(String, String, String)>,
    pub updated: Instant,
}

impl Session {
    pub fn new(project: String) -> Self {
        Self { project, step: String::new(), working: false, todos: None, tasks: Vec::new(), updated: Instant::now() }
    }

    /// (done, total, current item)
    pub fn progress(&self) -> (u32, u32, String) {
        if let Some((d, t, c)) = &self.todos {
            if *t > 0 {
                return (*d, *t, c.clone());
            }
        }
        let live: Vec<_> = self.tasks.iter().filter(|t| t.2 != "deleted").collect();
        let done = live.iter().filter(|t| t.2 == "completed").count() as u32;
        let current = live.iter().find(|t| t.2 == "in_progress").map(|t| t.1.clone()).unwrap_or_default();
        (done, live.len() as u32, current)
    }

    pub fn all_done(&self) -> bool {
        let (d, t, _) = self.progress();
        t > 0 && d >= t
    }
}

pub struct ProgressItem {
    pub id: String,
    pub title: String,
    pub value: Option<f32>,
    pub text: String,
}

pub struct Notice {
    pub title: String,
    pub text: String,
}
