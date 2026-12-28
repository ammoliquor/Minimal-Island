//! Local HTTP endpoint on 127.0.0.1 for Claude Code hooks and islandctl.
//! Every request must carry the token from %APPDATA%\Island\token in X-Island-Token.
//!
//!   POST /hook?event=<ClaudeHookEvent>   body: the hook's JSON; PermissionRequest waits for Allow/Deny
//!   POST /progress  {id, title, value 0-100 | null, text, done}
//!   POST /ask       {title, text, timeout}  ->  {"answer": "yes" | "no" | "timeout"}
//!   POST /notify    {title, text}
//!   POST /awake     {mode: "off" | "on" | "for", minutes, screen}

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::state::*;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub fn start(token: String, out: Notifier) {
    std::thread::spawn(move || {
        let listener = match TcpListener::bind(("127.0.0.1", island::PORT)) {
            Ok(l) => l,
            Err(e) => {
                crate::util::log(&format!("bridge: can't listen on port {}: {e}", island::PORT));
                return;
            }
        };
        for conn in listener.incoming() {
            let Ok(stream) = conn else { continue };
            let token = token.clone();
            let out = out.clone();
            std::thread::spawn(move || handle(stream, &token, &out));
        }
    });
}

struct Request {
    method: String,
    path: String,
    query: String,
    token: String,
    body: Vec<u8>,
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn read_request(s: &mut TcpStream) -> Option<Request> {
    s.set_read_timeout(Some(Duration::from_secs(5))).ok();
    let mut buf = Vec::new();
    let mut tmp = [0u8; 8192];
    let head_end = loop {
        let n = s.read(&mut tmp).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(p) = find(&buf, b"\r\n\r\n") {
            break p;
        }
        if buf.len() > 64 * 1024 {
            return None;
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split_whitespace();
    let method = first.next()?.to_string();
    let target = first.next()?.to_string();
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (target, String::new()),
    };
    let mut len = 0usize;
    let mut token = String::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            match k.trim().to_ascii_lowercase().as_str() {
                "content-length" => len = v.trim().parse().unwrap_or(0),
                "x-island-token" => token = v.trim().to_string(),
                _ => {}
            }
        }
    }
    if len > 4 * 1024 * 1024 {
        return None;
    }
    let mut body = buf[head_end + 4..].to_vec();
    while body.len() < len {
        let n = s.read(&mut tmp).ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&tmp[..n]);
    }
    body.truncate(len);
    Some(Request { method, path, query, token, body })
}

fn respond(s: &mut TcpStream, status: u16, body: &str) {
    let reason = match status {
        200 => "OK",
        403 => "Forbidden",
        404 => "Not Found",
        _ => "Bad Request",
    };
    let _ = write!(
        s,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = s.flush();
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn handle(mut s: TcpStream, token: &str, out: &Notifier) {
    let Some(req) = read_request(&mut s) else { return };
    if !same(&req.token, token) {
        respond(&mut s, 403, "{}");
        return;
    }
    if req.method != "POST" {
        respond(&mut s, 404, "{}");
        return;
    }
    let j: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
    match req.path.as_str() {
        "/hook" => {
            let event = req.query.split('&').find_map(|kv| kv.strip_prefix("event=")).unwrap_or("").to_string();
            hook(&mut s, &event, &j, out);
        }
        "/progress" => {
            respond(&mut s, 200, "{}");
            out.send(Event::Progress {
                id: str_of(&j, "id").if_empty("default"),
                title: str_of(&j, "title"),
                value: j["value"].as_f64().map(|v| (if v > 1.0 { v / 100.0 } else { v }).clamp(0.0, 1.0) as f32),
                text: str_of(&j, "text"),
                done: j["done"].as_bool().unwrap_or(false),
            });
        }
        "/notify" => {
            respond(&mut s, 200, "{}");
            out.send(Event::Notify { title: str_of(&j, "title").if_empty("Notification"), text: str_of(&j, "text") });
        }
        "/awake" => {
            respond(&mut s, 200, "{}");
            let req = match j["mode"].as_str().unwrap_or("on") {
                "off" => AwakeReq::Off,
                "for" => AwakeReq::For(j["minutes"].as_u64().unwrap_or(60).clamp(1, 60 * 24 * 30) as u32),
                _ => AwakeReq::On,
            };
            out.send(Event::Awake { req, screen: j["screen"].as_bool() });
        }
        "/ask" => {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let (tx, rx) = mpsc::channel();
            out.send(Event::Ask(AskReq { id, title: str_of(&j, "title").if_empty("Continue?"), text: str_of(&j, "text"), reply: tx }));
            let limit = Duration::from_secs(j["timeout"].as_u64().unwrap_or(120).clamp(5, 3600));
            let answer = wait(&s, &rx, limit);
            out.send(Event::AskGone(id));
            let answer = match answer {
                Some(true) => "yes",
                Some(false) => "no",
                None => "timeout",
            };
            respond(&mut s, 200, &json!({ "answer": answer }).to_string());
        }
        "/ping" => respond(&mut s, 200, "{\"ok\":true}"),
        _ => respond(&mut s, 404, "{}"),
    }
}

/// Waits for the UI's answer. Gives up if the caller hangs up (e.g. you answered in the terminal) or on timeout.
fn wait<T>(s: &TcpStream, rx: &mpsc::Receiver<T>, limit: Duration) -> Option<T> {
    let start = Instant::now();
    let _ = s.set_nonblocking(true);
    let mut result = None;
    loop {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(v) => {
                result = Some(v);
                break;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        let mut b = [0u8; 1];
        match s.peek(&mut b) {
            Ok(0) => break,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(_) => break,
            Ok(_) => {}
        }
        if start.elapsed() > limit {
            break;
        }
    }
    let _ = s.set_nonblocking(false);
    result
}

trait IfEmpty {
    fn if_empty(self, d: &str) -> String;
}
impl IfEmpty for String {
    fn if_empty(self, d: &str) -> String {
        if self.is_empty() { d.to_string() } else { self }
    }
}

fn str_of(j: &Value, key: &str) -> String {
    j[key].as_str().unwrap_or("").to_string()
}

fn short(s: &str, max: usize) -> String {
    let s = s.trim();
    let first_line = s.lines().next().unwrap_or("");
    let mut out: String = first_line.chars().take(max).collect();
    if first_line.chars().count() > max || s.lines().count() > 1 {
        out.push('…');
    }
    out
}

fn file_name(p: &str) -> String {
    p.rsplit(['/', '\\']).next().unwrap_or(p).to_string()
}

/// What a permission request is about, for the card.
fn describe(tool: &str, input: &Value) -> String {
    let field = |k: &str| input[k].as_str().unwrap_or("").to_string();
    let text = match tool {
        "Bash" | "PowerShell" => field("command"),
        "Edit" | "MultiEdit" | "Write" | "Read" | "NotebookEdit" => field("file_path"),
        "WebFetch" => field("url"),
        "WebSearch" => field("query"),
        "Task" | "Agent" => field("description"),
        _ => input
            .as_object()
            .and_then(|o| o.values().find_map(|v| v.as_str().map(str::to_string)))
            .unwrap_or_else(|| input.to_string()),
    };
    text.chars().take(400).collect()
}

/// A short "what Claude is doing" line.
fn step(tool: &str, input: &Value) -> String {
    let field = |k: &str| input[k].as_str().unwrap_or("").to_string();
    match tool {
        "Bash" | "PowerShell" => {
            let d = field("description");
            if d.is_empty() { format!("Running {}", short(&field("command"), 60)) } else { short(&d, 70) }
        }
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => format!("Editing {}", file_name(&field("file_path"))),
        "Read" => format!("Reading {}", file_name(&field("file_path"))),
        "Grep" | "Glob" => "Searching the code".into(),
        "WebFetch" | "WebSearch" => "Browsing the web".into(),
        "Task" | "Agent" => format!("Delegating: {}", short(&field("description"), 60)),
        "TodoWrite" | "TaskCreate" | "TaskUpdate" => "Planning".into(),
        t if t.starts_with("mcp__") => format!("Using {}", t.rsplit("__").next().unwrap_or(t)),
        t => format!("Using {t}"),
    }
}

fn hook(s: &mut TcpStream, event: &str, j: &Value, out: &Notifier) {
    let session = str_of(j, "session_id");
    let cwd = str_of(j, "cwd");
    let project = file_name(cwd.trim_end_matches(['/', '\\']));
    let tool = str_of(j, "tool_name");
    if event == "PermissionRequest" {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        out.send(Event::Permission(PermReq { id, project, tool, detail: describe(&str_of(j, "tool_name"), &j["tool_input"]), reply: tx }));
        let decision = wait(s, &rx, Duration::from_secs(110));
        out.send(Event::PermissionGone(id));
        let behavior = match decision {
            Some(Decision::Allow) => json!({ "behavior": "allow" }),
            Some(Decision::Deny) => json!({ "behavior": "deny", "message": "The user denied this from Island." }),
            // "In terminal", timeout or hang-up: print nothing, Claude Code asks in the terminal.
            _ => {
                respond(s, 200, "");
                return;
            }
        };
        let body = json!({ "hookSpecificOutput": { "hookEventName": "PermissionRequest", "decision": behavior } });
        respond(s, 200, &body.to_string());
        return;
    }

    // Everything else is information only: answer at once so the hook exits quickly.
    respond(s, 200, "");
    let kind = match event {
        "UserPromptSubmit" => Some(AgentKind::Prompt),
        "PreToolUse" => Some(AgentKind::Step(step(&tool, &j["tool_input"]))),
        "PostToolUse" => match tool.as_str() {
            "TodoWrite" => {
                let todos = j["tool_input"]["todos"].as_array().cloned().unwrap_or_default();
                let done = todos.iter().filter(|t| t["status"] == "completed").count() as u32;
                let current = todos
                    .iter()
                    .find(|t| t["status"] == "in_progress")
                    .map(|t| t["activeForm"].as_str().or(t["content"].as_str()).unwrap_or("").to_string())
                    .unwrap_or_default();
                Some(AgentKind::Todos { done, total: todos.len() as u32, current })
            }
            "TaskCreate" => {
                let r = &j["tool_response"];
                let id = [&r["task"]["id"], &r["id"], &r["taskId"]]
                    .iter()
                    .find_map(|v| v.as_str().map(str::to_string).or_else(|| v.as_u64().map(|n| n.to_string())))
                    .unwrap_or_default();
                Some(AgentKind::TaskCreated { id, subject: str_of(&j["tool_input"], "subject") })
            }
            "TaskUpdate" => {
                let input = &j["tool_input"];
                let id = input["taskId"].as_str().map(str::to_string).or_else(|| input["taskId"].as_u64().map(|n| n.to_string()));
                id.map(|id| AgentKind::TaskUpdated { id, status: str_of(input, "status") })
            }
            _ => None,
        },
        "Stop" => Some(AgentKind::Stop(short(&str_of(j, "last_assistant_message"), 120))),
        "Notification" => Some(AgentKind::Notify(short(&str_of(j, "message"), 120))),
        _ => None,
    };
    if let Some(kind) = kind {
        out.send(Event::Agent(AgentEvent { session, project, kind }));
    }
}
