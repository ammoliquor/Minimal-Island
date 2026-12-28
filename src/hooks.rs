//! Connect / disconnect Claude Code: adds or removes Island's hooks in ~/.claude/settings.json.
//! Only entries whose command runs islandctl with --hook are ever touched; a backup is kept next to the file.

use std::path::PathBuf;

use serde_json::{Map, Value, json};

const MARK: &str = "islandctl";

/// (event, matcher, timeout seconds, async). Only PermissionRequest makes Claude wait for Island.
const EVENTS: &[(&str, Option<&str>, u32, bool)] = &[
    ("PermissionRequest", Some("*"), 120, false),
    ("PreToolUse", Some("*"), 5, true),
    ("PostToolUse", Some("TodoWrite|TaskCreate|TaskUpdate"), 5, true),
    ("UserPromptSubmit", None, 5, true),
    ("Notification", None, 5, true),
    ("Stop", None, 5, true),
];

fn settings_path() -> PathBuf {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
    home.join(".claude").join("settings.json")
}

fn ctl_path() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    exe.with_file_name("islandctl.exe")
}

fn command(event: &str) -> String {
    // Claude Code runs hooks through Git Bash on Windows: forward slashes, quoted.
    format!("\"{}\" --hook {event}", ctl_path().to_string_lossy().replace('\\', "/"))
}

fn is_ours(hook: &Value) -> bool {
    hook["command"].as_str().is_some_and(|c| c.contains(MARK) && c.contains("--hook"))
}

fn load() -> Result<Value, String> {
    match std::fs::read_to_string(settings_path()) {
        Ok(text) if text.trim().is_empty() => Ok(json!({})),
        Ok(text) => serde_json::from_str(&text).map_err(|e| format!("~/.claude/settings.json isn't valid JSON ({e}); not changing it")),
        Err(_) => Ok(json!({})),
    }
}

fn save(root: &Value) -> Result<(), String> {
    let path = settings_path();
    if path.exists() {
        let _ = std::fs::copy(&path, path.with_file_name("settings.json.island-backup"));
    } else if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let text = serde_json::to_string_pretty(root).map_err(|e| e.to_string())?;
    std::fs::write(&path, text + "\n").map_err(|e| e.to_string())
}

pub fn is_connected() -> bool {
    load().is_ok_and(|root| {
        root["hooks"]
            .as_object()
            .is_some_and(|h| h.values().filter_map(Value::as_array).flatten().any(|e| e["hooks"].as_array().is_some_and(|l| l.iter().any(is_ours))))
    })
}

/// Removes our hook entries from every event list; drops lists that end up empty.
fn remove_ours(hooks: &mut Map<String, Value>) {
    for list in hooks.values_mut() {
        if let Some(entries) = list.as_array_mut() {
            for entry in entries.iter_mut() {
                if let Some(inner) = entry["hooks"].as_array_mut() {
                    inner.retain(|h| !is_ours(h));
                }
            }
            entries.retain(|e| e["hooks"].as_array().is_none_or(|l| !l.is_empty()));
        }
    }
    hooks.retain(|_, list| list.as_array().is_none_or(|l| !l.is_empty()));
}

pub fn connect() -> Result<(), String> {
    if !ctl_path().exists() {
        return Err(format!("{} is missing", ctl_path().display()));
    }
    let mut root = load()?;
    if !root.is_object() {
        root = json!({});
    }
    let obj = root.as_object_mut().unwrap();
    let hooks = obj.entry("hooks").or_insert_with(|| json!({}));
    if !hooks.is_object() {
        *hooks = json!({});
    }
    let hooks = hooks.as_object_mut().unwrap();
    remove_ours(hooks);
    for (event, matcher, timeout, is_async) in EVENTS {
        let mut hook = json!({ "type": "command", "command": command(event), "timeout": timeout });
        if *is_async {
            hook["async"] = json!(true);
        }
        let mut entry = Map::new();
        if let Some(m) = matcher {
            entry.insert("matcher".into(), json!(m));
        }
        entry.insert("hooks".into(), json!([hook]));
        let list = hooks.entry(event.to_string()).or_insert_with(|| json!([]));
        if let Some(arr) = list.as_array_mut() {
            arr.push(Value::Object(entry));
        }
    }
    save(&root)
}

pub fn disconnect() -> Result<(), String> {
    let mut root = load()?;
    if let Some(obj) = root.as_object_mut() {
        if let Some(hooks) = obj.get_mut("hooks").and_then(Value::as_object_mut) {
            remove_ours(hooks);
            if hooks.is_empty() {
                obj.remove("hooks");
            }
        }
    }
    save(&root)
}
