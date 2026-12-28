//! islandctl: talk to the Island overlay from scripts, terminals and Claude Code hooks.
//!
//!   islandctl --hook <Event>                 (used by Claude Code hooks; reads the hook JSON on stdin)
//!   islandctl progress <title> [percent] [--text T] [--id ID]
//!   islandctl progress --done [--id ID]
//!   islandctl ask <title> [details] [--timeout SECONDS]   exit 0 = yes, 1 = no, 2 = no answer
//!   islandctl notify <title> [text]
//!   islandctl awake off | on | 30m | 2h | 90 | until 18:30   [--screen | --no-screen]

use std::io::Read;
use std::time::Duration;

use island::client;
use serde_json::{Value, json};

fn main() {
    std::process::exit(run());
}

const USAGE: &str = "islandctl: control the Island overlay

  islandctl progress <title> [percent] [--text T] [--id ID]
  islandctl progress --done [--id ID]
  islandctl ask <title> [details] [--timeout SECONDS]   (exit 0 yes, 1 no, 2 no answer)
  islandctl notify <title> [text]
  islandctl awake off|on|30m|2h|90|until 18:30 [--screen|--no-screen]
  islandctl --hook <Event>   (for Claude Code hooks)";

struct Args {
    pos: Vec<String>,
    flags: Vec<(String, Option<String>)>,
}

impl Args {
    fn parse(raw: &[String], valued: &[&str]) -> Args {
        let mut pos = Vec::new();
        let mut flags = Vec::new();
        let mut i = 0;
        while i < raw.len() {
            let a = &raw[i];
            if let Some(name) = a.strip_prefix("--") {
                if valued.contains(&name) && i + 1 < raw.len() {
                    flags.push((name.to_string(), Some(raw[i + 1].clone())));
                    i += 1;
                } else {
                    flags.push((name.to_string(), None));
                }
            } else {
                pos.push(a.clone());
            }
            i += 1;
        }
        Args { pos, flags }
    }
    fn has(&self, name: &str) -> bool {
        self.flags.iter().any(|(n, _)| n == name)
    }
    fn value(&self, name: &str) -> Option<&str> {
        self.flags.iter().find(|(n, _)| n == name).and_then(|(_, v)| v.as_deref())
    }
}

fn run() -> i32 {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = raw.first() else {
        eprintln!("{USAGE}");
        return 64;
    };
    let rest = &raw[1..];
    match cmd.as_str() {
        "--hook" => hook(rest.first().map(String::as_str).unwrap_or("Notification")),
        "progress" => progress(Args::parse(rest, &["text", "id"])),
        "ask" => ask(Args::parse(rest, &["timeout"])),
        "notify" => notify(Args::parse(rest, &[])),
        "awake" => awake(Args::parse(rest, &[])),
        "-h" | "--help" | "help" => {
            println!("{USAGE}");
            0
        }
        _ => {
            eprintln!("{USAGE}");
            64
        }
    }
}

/// Claude Code hook: forward the event; for PermissionRequest wait for the click and print the decision.
/// Always exits 0 so Claude Code carries on (asking in the terminal) if Island is closed.
fn hook(event: &str) -> i32 {
    let event: String = event.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    let mut body = Vec::new();
    let _ = std::io::stdin().read_to_end(&mut body);
    let permission = event == "PermissionRequest";
    let timeout = Duration::from_secs(if permission { 115 } else { 3 });
    if let Ok(r) = client::post(&format!("/hook?event={event}"), &body, timeout) {
        if permission && r.status == 200 && !r.body.trim().is_empty() {
            print!("{}", r.body);
        }
    }
    0
}

fn send(path: &str, body: Value, timeout: Duration) -> Result<client::Response, i32> {
    client::post(path, body.to_string().as_bytes(), timeout).map_err(|e| {
        eprintln!("islandctl: {e}");
        3
    })
}

fn progress(a: Args) -> i32 {
    let id = a.value("id").unwrap_or("default");
    let body = if a.has("done") {
        json!({ "id": id, "done": true, "title": a.pos.first() })
    } else {
        let Some(title) = a.pos.first() else {
            eprintln!("usage: islandctl progress <title> [percent] [--text T] [--id ID]");
            return 64;
        };
        let value = a.pos.get(1).and_then(|v| v.trim_end_matches('%').parse::<f64>().ok());
        json!({ "id": id, "title": title, "value": value, "text": a.value("text").unwrap_or("") })
    };
    match send("/progress", body, Duration::from_secs(3)) {
        Ok(_) => 0,
        Err(code) => code,
    }
}

fn ask(a: Args) -> i32 {
    let Some(title) = a.pos.first() else {
        eprintln!("usage: islandctl ask <title> [details] [--timeout SECONDS]");
        return 64;
    };
    let timeout: u64 = a.value("timeout").and_then(|t| t.parse().ok()).unwrap_or(120).clamp(5, 3600);
    let body = json!({ "title": title, "text": a.pos.get(1).map(String::as_str).unwrap_or(""), "timeout": timeout });
    match send("/ask", body, Duration::from_secs(timeout + 5)) {
        Ok(r) => {
            let answer = serde_json::from_str::<Value>(&r.body)
                .ok()
                .and_then(|v| v["answer"].as_str().map(str::to_string))
                .unwrap_or_else(|| "timeout".into());
            println!("{answer}");
            match answer.as_str() {
                "yes" => 0,
                "no" => 1,
                _ => 2,
            }
        }
        Err(_) => 2,
    }
}

fn notify(a: Args) -> i32 {
    let Some(title) = a.pos.first() else {
        eprintln!("usage: islandctl notify <title> [text]");
        return 64;
    };
    let body = json!({ "title": title, "text": a.pos.get(1).map(String::as_str).unwrap_or("") });
    match send("/notify", body, Duration::from_secs(3)) {
        Ok(_) => 0,
        Err(code) => code,
    }
}

fn awake(a: Args) -> i32 {
    let screen = if a.has("screen") {
        Some(true)
    } else if a.has("no-screen") {
        Some(false)
    } else {
        None
    };
    let arg = a.pos.first().map(|s| s.to_ascii_lowercase()).unwrap_or_else(|| "on".into());
    let body = match arg.as_str() {
        "off" | "stop" => json!({ "mode": "off", "screen": screen }),
        "on" | "indefinite" | "forever" => json!({ "mode": "on", "screen": screen }),
        "until" => {
            let Some(minutes) = a.pos.get(1).and_then(|t| minutes_until(t)) else {
                eprintln!("usage: islandctl awake until HH:MM");
                return 64;
            };
            json!({ "mode": "for", "minutes": minutes, "screen": screen })
        }
        other => {
            let Some(minutes) = parse_duration(other) else {
                eprintln!("islandctl: can't read '{other}' (try 45m, 2h, 1h30m or 90)");
                return 64;
            };
            json!({ "mode": "for", "minutes": minutes, "screen": screen })
        }
    };
    match send("/awake", body, Duration::from_secs(3)) {
        Ok(_) => 0,
        Err(code) => code,
    }
}

/// "90" = 90 minutes, "45m", "2h", "1h30m", "1.5h".
fn parse_duration(s: &str) -> Option<u32> {
    if let Ok(m) = s.parse::<f64>() {
        return (m > 0.0).then_some(m.round() as u32);
    }
    let mut total = 0.0;
    let mut num = String::new();
    for c in s.chars() {
        match c {
            '0'..='9' | '.' => num.push(c),
            'h' => {
                total += num.parse::<f64>().ok()? * 60.0;
                num.clear();
            }
            'm' => {
                total += num.parse::<f64>().ok()?;
                num.clear();
            }
            _ => return None,
        }
    }
    if !num.is_empty() {
        total += num.parse::<f64>().ok()?;
    }
    (total >= 1.0).then_some(total.round() as u32)
}

/// Minutes from now until the next HH:MM (local time); tomorrow if that time already passed today.
fn minutes_until(t: &str) -> Option<u32> {
    let (h, m) = t.split_once(':')?;
    let (h, m): (i32, i32) = (h.parse().ok()?, m.parse().ok()?);
    if !(0..24).contains(&h) || !(0..60).contains(&m) {
        return None;
    }
    let now = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let now_min = now.wHour as i32 * 60 + now.wMinute as i32;
    let mut diff = h * 60 + m - now_min;
    if diff <= 0 {
        diff += 24 * 60;
    }
    Some(diff as u32)
}
