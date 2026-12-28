//! Small helpers: logging, the bridge token, autostart and bringing a media app to the front.

use std::ffi::c_void;
use std::io::Write;

use windows::Win32::Foundation::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PCWSTR, PWSTR, w};

use island::paths;

/// Appends a line to %APPDATA%\Island\island.log (kept under 256 KB).
pub fn log(msg: &str) {
    let dir = paths::data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("island.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 256 * 1024) {
        let _ = std::fs::remove_file(&path);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let _ = writeln!(f, "{secs} {msg}");
    }
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Reads the bridge token, creating a random one on first start.
pub fn ensure_token() -> String {
    if let Some(t) = paths::read_token() {
        return t;
    }
    use std::hash::{BuildHasher, Hasher};
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let mut token = String::new();
    for i in 0..4u64 {
        // RandomState is seeded from the OS's random source.
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(i);
        h.write_u128(nanos);
        h.write_u32(std::process::id());
        token.push_str(&format!("{:016x}", h.finish()));
    }
    let _ = std::fs::create_dir_all(paths::data_dir());
    let _ = std::fs::write(paths::token_path(), &token);
    token
}

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("Island");

pub fn autostart_enabled() -> bool {
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE, RRF_RT_REG_SZ, None, None, None) == ERROR_SUCCESS }
}

pub fn set_autostart(on: bool) {
    unsafe {
        if on {
            let Ok(exe) = std::env::current_exe() else { return };
            let value = wide(&format!("\"{}\"", exe.display()));
            let _ = RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN_KEY,
                RUN_VALUE,
                REG_SZ.0,
                Some(value.as_ptr() as *const c_void),
                (value.len() * 2) as u32,
            );
        } else {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE);
        }
    }
}

pub fn shell_open(file: &str, params: &str) {
    let f = wide(file);
    let p = wide(params);
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        ShellExecuteW(None, w!("open"), PCWSTR(f.as_ptr()), PCWSTR(p.as_ptr()), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

/// Executable names to look for, from a media session's SourceAppUserModelId. Examples:
/// "Spotify.exe", "Chrome", "MSEdge", "308046B0AF4A39CB" (Firefox),
/// "Brave._crx_agimnkij…" / "Chrome._crx_mnkp….UserData.Profile1" (sites installed as apps),
/// "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify" (Store apps).
fn exe_candidates(id: &str) -> Vec<String> {
    fn push(c: &mut Vec<String>, s: String) {
        if !c.contains(&s) {
            c.push(s);
        }
    }
    let lower = id.to_ascii_lowercase();
    let mut c = Vec::new();
    if lower.ends_with(".exe") {
        push(&mut c, lower.rsplit(['\\', '/']).next().unwrap_or(&lower).to_string());
    } else if let Some((pkg, app)) = lower.split_once('!') {
        push(&mut c, format!("{app}.exe"));
        let vendor_app = pkg.split('_').next().unwrap_or(pkg);
        if let Some(name) = vendor_app.rsplit('.').next() {
            push(&mut c, format!("{name}.exe"));
        }
    } else {
        if lower == "308046b0af4a39cb" || lower.starts_with("firefox") {
            push(&mut c, "firefox.exe".into());
        }
        let head = lower.split(['.', '_']).next().unwrap_or(&lower);
        push(&mut c, format!("{head}.exe"));
        push(&mut c, format!("{lower}.exe"));
    }
    c
}

/// Brings the app behind a media session to the front. `title` (what's playing) picks the right window
/// when the app has several, e.g. a browser whose tab is titled after the video.
pub fn open_app(id: &str, title: &str) {
    if id.is_empty() {
        return;
    }
    let candidates = exe_candidates(id);
    for exe in &candidates {
        if let Some(hwnd) = find_window(exe, title) {
            bring_to_front(hwnd);
            log(&format!("open media app: {id} -> window of {exe}"));
            return;
        }
    }
    // No visible window (e.g. Spotify closed to the tray): start it again; single-instance apps show their window.
    for exe in &candidates {
        if let Some(path) = process_path(exe) {
            shell_open(&path, "");
            log(&format!("open media app: {id} -> relaunched {path}"));
            return;
        }
    }
    if id.contains('!') {
        shell_open("explorer.exe", &format!("shell:AppsFolder\\{id}"));
        log(&format!("open media app: {id} -> activated Store app"));
        return;
    }
    log(&format!("open media app: {id} -> nothing found (tried {candidates:?})"));
}

fn bring_to_front(hwnd: HWND) {
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        // Windows can refuse a foreground switch; SwitchToThisWindow is what Alt+Tab uses and isn't refused.
        if !SetForegroundWindow(hwnd).as_bool() || GetForegroundWindow() != hwnd {
            SwitchToThisWindow(hwnd, true);
        }
    }
}

fn image_name(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(h);
        ok.then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
}

struct Search {
    exe: String,
    /// Lower-cased media title; a window whose title contains it wins.
    hint: String,
    first: Option<HWND>,
    best: Option<HWND>,
}

unsafe extern "system" fn enum_proc(hwnd: HWND, lp: LPARAM) -> BOOL {
    unsafe {
        let search = &mut *(lp.0 as *mut Search);
        let shown = IsWindowVisible(hwnd).as_bool();
        let owned = GetWindow(hwnd, GW_OWNER).is_ok_and(|o| !o.is_invalid());
        let len = GetWindowTextLengthW(hwnd);
        if !shown || owned || len == 0 {
            return true.into();
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let Some(path) = image_name(pid) else { return true.into() };
        let name = path.rsplit('\\').next().unwrap_or("").to_ascii_lowercase();
        if name != search.exe {
            return true.into();
        }
        if search.first.is_none() {
            search.first = Some(hwnd);
        }
        if !search.hint.is_empty() {
            let mut buf = vec![0u16; len as usize + 1];
            let n = GetWindowTextW(hwnd, &mut buf);
            let title = String::from_utf16_lossy(&buf[..n.max(0) as usize]).to_lowercase();
            if title.contains(&search.hint) {
                search.best = Some(hwnd);
                return false.into();
            }
        }
        true.into()
    }
}

fn find_window(exe: &str, title: &str) -> Option<HWND> {
    let mut search = Search { exe: exe.to_string(), hint: title.trim().to_lowercase(), first: None, best: None };
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut search as *mut Search as isize));
    }
    search.best.or(search.first)
}

fn process_path(exe: &str) -> Option<String> {
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut result = None;
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..len]).to_ascii_lowercase();
                if name == exe {
                    result = image_name(entry.th32ProcessID);
                    if result.is_some() {
                        break;
                    }
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::exe_candidates;

    #[test]
    fn media_app_ids_map_to_executables() {
        assert_eq!(exe_candidates("Spotify.exe")[0], "spotify.exe");
        assert_eq!(exe_candidates("Brave._crx_agimnkijcamfeangaknmldooml")[0], "brave.exe");
        assert_eq!(exe_candidates("Chrome._crx_mnkpkfhbjogjoma.UserData.Profile1")[0], "chrome.exe");
        assert_eq!(exe_candidates("Chrome")[0], "chrome.exe");
        assert_eq!(exe_candidates("MSEdge")[0], "msedge.exe");
        assert_eq!(exe_candidates("308046B0AF4A39CB")[0], "firefox.exe");
        let store = exe_candidates("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify");
        assert_eq!(store[0], "spotify.exe");
        assert!(store.contains(&"spotifymusic.exe".to_string()));
    }
}
