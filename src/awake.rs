//! Keep the PC (and optionally the screen) awake, like PowerToys Awake.
//! Uses SetThreadExecutionState on the UI thread; Windows drops the request by itself if Island exits or crashes.

use std::time::{Duration, Instant};

use windows::Win32::System::Power::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Off,
    Indefinite,
    Until(Instant),
}

pub struct Awake {
    pub mode: Mode,
    pub screen: bool,
    /// Minutes of the preset that started a timed run (to highlight its chip).
    pub preset: u32,
}

impl Awake {
    pub fn new(screen: bool) -> Self {
        Self { mode: Mode::Off, screen, preset: 0 }
    }

    pub fn set(&mut self, mode: Mode, preset: u32) {
        self.mode = mode;
        self.preset = preset;
        self.apply();
    }

    pub fn set_screen(&mut self, on: bool) {
        self.screen = on;
        self.apply();
    }

    pub fn apply(&self) {
        let mut flags = ES_CONTINUOUS;
        if self.active() {
            flags |= ES_SYSTEM_REQUIRED;
            if self.screen {
                flags |= ES_DISPLAY_REQUIRED;
            }
        }
        unsafe {
            SetThreadExecutionState(flags);
        }
    }

    pub fn active(&self) -> bool {
        self.mode != Mode::Off
    }

    pub fn remaining(&self) -> Option<Duration> {
        match self.mode {
            Mode::Until(t) => Some(t.saturating_duration_since(Instant::now())),
            _ => None,
        }
    }
}

pub fn fmt_duration(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}h {:02}m", s / 3600, (s % 3600) / 60)
    } else if s >= 60 {
        format!("{}m", s.div_ceil(60))
    } else {
        format!("{s}s")
    }
}
