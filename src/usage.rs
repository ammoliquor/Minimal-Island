//! Claude plan usage (5-hour session and weekly limits), the same numbers as claude.ai's usage page.
//!
//! Reads only the access token Claude Code keeps in ~/.claude/.credentials.json (never the refresh token) and
//! sends it only to api.anthropic.com, through Windows' built-in HTTP client. Checks every 5 minutes, or when
//! asked (the island was expanded and the last check is over a minute old).

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use serde_json::Value;
use windows::Foundation::Uri;
use windows::Web::Http::Filters::{HttpBaseProtocolFilter, HttpCacheReadBehavior, HttpCacheWriteBehavior};
use windows::Web::Http::{HttpClient, HttpMethod, HttpRequestMessage};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::{HSTRING, h};

use crate::state::{Event, Notifier};

const URL: &str = "https://api.anthropic.com/api/oauth/usage";
const EVERY: Duration = Duration::from_secs(5 * 60);
const MIN_GAP: Duration = Duration::from_secs(60);

#[derive(Clone, Default)]
pub struct Usage {
    /// 5-hour session limit, percent used.
    pub session: Option<u32>,
    /// When the session limit resets, local time ("3:40 PM").
    pub resets: String,
    /// Weekly limit, percent used.
    pub weekly: Option<u32>,
    /// Why there are no numbers (not logged in, login expired, offline…).
    pub problem: String,
}

pub struct UsageWatch {
    tx: Sender<()>,
}

impl UsageWatch {
    pub fn start(out: Notifier) -> UsageWatch {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || run(rx, out));
        UsageWatch { tx }
    }

    /// Check now unless the last check was very recent.
    pub fn refresh(&self) {
        let _ = self.tx.send(());
    }
}

fn run(rx: Receiver<()>, out: Notifier) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mut last: Option<Instant> = None;
    let mut wait = Duration::ZERO;
    loop {
        match rx.recv_timeout(wait) {
            Ok(()) => {
                if last.is_some_and(|t| t.elapsed() < MIN_GAP) {
                    wait = EVERY.saturating_sub(last.map(|t| t.elapsed()).unwrap_or_default());
                    continue;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        let (usage, backoff) = check();
        last = Some(Instant::now());
        wait = backoff.unwrap_or(EVERY);
        crate::util::log(&format!(
            "usage: session {:?}% weekly {:?}% resets '{}' {}",
            usage.session, usage.weekly, usage.resets, usage.problem
        ));
        out.send(Event::Usage(usage));
    }
}

/// One check. The second value asks to wait longer than usual before the next one (rate limit).
fn check() -> (Usage, Option<Duration>) {
    let problem = |p: &str| Usage { problem: p.to_string(), ..Default::default() };
    let Some(token) = read_token() else {
        return (problem("Sign in to Claude Code to see usage"), None);
    };
    match fetch(&token) {
        Ok((200, body)) => match serde_json::from_str::<Value>(&body) {
            Ok(v) => (parse(&v), None),
            Err(_) => (problem("Couldn't read the usage reply"), None),
        },
        Ok((401, _)) | Ok((403, _)) => (problem("Login expired: run claude to refresh"), None),
        Ok((429, _)) => (problem("Usage check rate-limited; retrying later"), Some(Duration::from_secs(15 * 60))),
        Ok((code, _)) => (problem(&format!("Usage check failed (HTTP {code})")), None),
        Err(_) => (problem("Offline: usage unavailable"), None),
    }
}

fn read_token() -> Option<String> {
    let home = std::env::var_os("USERPROFILE")?;
    let path = std::path::Path::new(&home).join(".claude").join(".credentials.json");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    let oauth = &v["claudeAiOauth"];
    let expires = oauth["expiresAt"].as_f64().unwrap_or(f64::MAX);
    let now_ms = crate::settings::unix_now() as f64 * 1000.0;
    if expires <= now_ms {
        return None;
    }
    oauth["accessToken"].as_str().filter(|t| !t.trim().is_empty()).map(str::to_string)
}

fn fetch(token: &str) -> windows::core::Result<(i32, String)> {
    // No HTTP cache: every check must reach Anthropic.
    let filter = HttpBaseProtocolFilter::new()?;
    let cache = filter.CacheControl()?;
    cache.SetReadBehavior(HttpCacheReadBehavior::NoCache)?;
    cache.SetWriteBehavior(HttpCacheWriteBehavior::NoCache)?;
    let client = HttpClient::Create(&filter)?;
    let req = HttpRequestMessage::Create(&HttpMethod::Get()?, &Uri::CreateUri(&HSTRING::from(URL))?)?;
    let headers = req.Headers()?;
    headers.TryAppendWithoutValidation(h!("anthropic-beta"), h!("oauth-2025-04-20"))?;
    headers.TryAppendWithoutValidation(h!("Authorization"), &HSTRING::from(format!("Bearer {token}")))?;
    let resp = client.SendRequestAsync(&req)?.join()?;
    let code = resp.StatusCode()?.0;
    let body = resp.Content()?.ReadAsStringAsync()?.join()?.to_string_lossy();
    Ok((code, body))
}

fn parse(v: &Value) -> Usage {
    let mut u = Usage::default();
    let mut session_reset = None;
    // Newer replies list limits by kind; older ones have five_hour / seven_day objects.
    if let Some(limits) = v["limits"].as_array() {
        for l in limits {
            let pct = l["percent"].as_f64().map(|p| p.round().clamp(0.0, 999.0) as u32);
            match l["kind"].as_str() {
                Some("session") => {
                    u.session = pct;
                    session_reset = l["resets_at"].as_str().map(str::to_string);
                }
                Some("weekly_all") => u.weekly = pct,
                _ => {}
            }
        }
    }
    if u.session.is_none() {
        u.session = v["five_hour"]["utilization"].as_f64().map(|p| p.round() as u32);
        session_reset = v["five_hour"]["resets_at"].as_str().map(str::to_string);
    }
    if u.weekly.is_none() {
        u.weekly = v["seven_day"]["utilization"].as_f64().map(|p| p.round() as u32);
    }
    u.resets = session_reset.as_deref().and_then(local_time).unwrap_or_default();
    if u.session.is_none() && u.weekly.is_none() {
        u.problem = "No usage limits on this account".into();
    }
    u
}

/// "2026-12-27T20:00:00.000000+00:00" → local "8:00 PM".
fn local_time(iso: &str) -> Option<String> {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime};
    let date = iso.get(0..10)?;
    let time = iso.get(11..19)?;
    let mut d = date.split('-').map(|x| x.parse::<u16>().ok());
    let mut t = time.split(':').map(|x| x.parse::<u16>().ok());
    let utc = SYSTEMTIME {
        wYear: d.next()??,
        wMonth: d.next()??,
        wDay: d.next()??,
        wHour: t.next()??,
        wMinute: t.next()??,
        wSecond: t.next()??,
        ..Default::default()
    };
    // Offset other than UTC ("+01:00"): apply it.
    let mut utc = utc;
    if let Some(off) = iso.get(iso.len().saturating_sub(6)..).filter(|o| o.starts_with('+') || o.starts_with('-')) {
        let sign: i64 = if off.starts_with('-') { 1 } else { -1 };
        let mins = off[1..3].parse::<i64>().ok()? * 60 + off[4..6].parse::<i64>().ok()?;
        if mins != 0 {
            let mut ft = FILETIME::default();
            unsafe { SystemTimeToFileTime(&utc, &mut ft).ok()? };
            let ticks = (((ft.dwHighDateTime as i64) << 32) | ft.dwLowDateTime as i64) + sign * mins * 60 * 10_000_000;
            let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
            unsafe { FileTimeToSystemTime(&ft, &mut utc).ok()? };
        }
    }
    let mut local = SYSTEMTIME::default();
    unsafe { SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()? };
    let (h, ampm) = match local.wHour {
        0 => (12, "AM"),
        1..=11 => (local.wHour, "AM"),
        12 => (12, "PM"),
        _ => (local.wHour - 12, "PM"),
    };
    Some(format!("{h}:{:02} {ampm}", local.wMinute))
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn reads_limits_list_and_legacy_fields() {
        let v = serde_json::json!({
            "five_hour": { "utilization": 42.0, "resets_at": "2026-01-05T10:00:00.000000+00:00" },
            "seven_day": { "utilization": 18.0 },
            "limits": [
                { "kind": "session", "percent": 81, "resets_at": "2026-01-05T10:00:00.000000+00:00" },
                { "kind": "weekly_all", "percent": 18 },
                { "kind": "weekly_scoped", "percent": 7 }
            ]
        });
        let u = parse(&v);
        assert_eq!(u.session, Some(81));
        assert_eq!(u.weekly, Some(18));
        assert!(!u.resets.is_empty());

        let legacy = serde_json::json!({ "five_hour": { "utilization": 42.4 }, "seven_day": { "utilization": 18.0 } });
        let u = parse(&legacy);
        assert_eq!((u.session, u.weekly), (Some(42), Some(18)));
    }
}
