# Island

A lightweight Dynamic Island for Windows: now playing, keep-awake, and Claude Code approvals with progress.

Native Win32 + Direct2D + DirectComposition. No WebView, no runtime, no auto-updater, no telemetry.
Idle: ~0% CPU, ~23 MB private memory. `island.exe` is ~0.7 MB.

## Features

- **Media**: artwork, title, controls and seek bar for whatever Windows' media controls report (Spotify, browsers, …).
  Click the island to expand it; click the artwork or title to bring the player to the front.
- **Keep awake** (like PowerToys Awake): Off / 30m / 1h / 2h / ∞ chips in the expanded island, more presets in the
  right-click menu, plus **Keep screen on**. Survives restarts; Windows drops it automatically if Island exits.
- **Claude Code**: permission requests appear as a card with **Allow / Deny / In terminal**. The pill shows what
  Claude is doing and its task-list progress (3/7 + bar), and a notice when it finishes.
  If Island isn't running, or you don't answer within ~110 s, Claude Code simply asks in the terminal as usual.
- **Any tool**: `islandctl` lets scripts, VS Code tasks and build tools show progress, notices and yes/no questions.

## Install / update

```powershell
powershell -ExecutionPolicy Bypass -File install.ps1
```

Builds a release and installs `island.exe` + `islandctl.exe` to `%LOCALAPPDATA%\Programs\Island`, then starts it.
Right-click the island (or the tray icon) for: keep-awake presets, **Claude Code approvals** (adds/removes the hooks
in `~/.claude/settings.json`, backup kept as `settings.json.island-backup`), **Start with Windows**, Quit.

Build requirements: Rust (GNU toolchain) and WinLibs MinGW (`winget install BrechtSanders.WinLibs.POSIX.UCRT`);
`.cargo/config.toml` points at its gcc and dlltool.

## islandctl

```text
islandctl progress "Building" 40 --text "step 2 of 5" [--id build]
islandctl progress --done [--id build]
islandctl ask "Deploy to prod?" "3 services will restart" [--timeout 60]   # exit 0 yes, 1 no, 2 no answer
islandctl notify "Tests passed" "142 tests, 0 failures"
islandctl awake 90m | 2h | on | off | until 18:30 [--screen | --no-screen]
```

VS Code task example (`.vscode/tasks.json`): run `islandctl notify "Build finished"` as a dependent task, or wrap a
script with `islandctl progress` calls.

## How it stays light

- One window that covers only the pill; the picture is a GPU swap chain composited by DWM.
- Nothing is drawn unless something changes; animations run only while the island moves.
- Media is event-driven (SMTC events), the bridge is a tiny blocking HTTP listener on 127.0.0.1:47823.
- The only periodic work: a 3-second full-screen check, and a 1-second redraw while the expanded island shows a
  running track or countdown.

## Security

The bridge listens on 127.0.0.1 only and requires the token in `%APPDATA%\Island\token` (readable only by your
Windows account) on every request, so web pages and other users can't send approvals or fake prompts.

## Files

`%APPDATA%\Island`: `settings.json`, `token`, `island.log`.
