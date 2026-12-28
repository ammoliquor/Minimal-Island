# Island

A lightweight Dynamic Island for Windows: now playing, Claude Code approvals, progress and plan usage,
keep-awake, and Wi-Fi, in a liquid-glass design.

Native Win32 + Direct2D + DirectComposition. No WebView, no runtime, no auto-updater, no telemetry.
Idle: ~0% CPU, ~26 MB private memory. `island.exe` is ~0.7 MB.

## Features

Click the pill to expand it; it folds back up as soon as the mouse leaves.

- **Home**: what's playing, Claude, and a footer with Wi-Fi, **Awake** and **More ›**.
- **Media**: artwork, title, controls and seek bar for whatever Windows' media controls report (Spotify, browsers, …).
  Click the artwork or title to bring the player to the front.
- **Claude Code**: permission requests appear as a card with **Allow / Deny / In terminal**. While Claude is working,
  the pill and the Home view show what it's doing and its task-list progress (3/7 + bar); a notice says when it
  finishes. If Island isn't running, or you don't answer within ~110 s, Claude Code simply asks in the terminal.
- **Claude usage**: a small ring with your 5-hour limit % inside and the weekly % beside it, plus when the limit
  resets. It turns red from 80%. Island reads only the access token Claude Code stores in
  `~/.claude/.credentials.json` (never the refresh token) and sends it only to `api.anthropic.com`; it checks every
  5 minutes, when you expand the island, and when Claude finishes.
- **Keep awake** (like PowerToys Awake): the **Awake** pill toggles it on until you turn it off; the **More** page has
  Off / 30m / 1h / 2h / ∞ and **Screen** (keep the display on), and the right-click menu has more presets. Survives
  restarts; Windows drops it automatically if Island exits.
- **More**: Wi-Fi, keep awake, and shortcuts to Bluetooth, Sound, Display and Settings.
- **Wi-Fi**: current network with **Disconnect**, nearby networks (click to connect), **Rescan**. Windows only lists
  nearby networks while Location services is on; otherwise Island offers to open that setting or Windows' own list.
- **Any tool**: `islandctl` lets scripts, VS Code tasks and build tools show progress, notices and yes/no questions.

## Look

"Liquid glass": a tinted, translucent slab with a sheen and an iridescent rim. Home takes its tint from the album
art, More and Wi-Fi turn twilight blue with an ice-blue rim, and Claude's prompts are warm amber; tints cross-fade
between pages and songs. Album art floats with a sheen and shadow, the seek bar glows, and buttons ripple faintly
on hover. There is no background blur.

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
- The only periodic work: a 3-second full-screen check, a 5-minute usage check, and, only while expanded, a 60 ms
  mouse check and a 1-second redraw while a track or countdown is running.

## Security

The bridge listens on 127.0.0.1 only and requires the token in `%APPDATA%\Island\token` (readable only by your
Windows account) on every request, so web pages and other users can't send approvals or fake prompts.

## Files

`%APPDATA%\Island`: `settings.json`, `token`, `island.log`.
