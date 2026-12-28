# Third-party code and references

Island's code is original, but its design draws on these MIT-licensed projects:

- **wjjkld/dynamic-island-windows** (MIT): the approach of Rust + Win32 + Direct2D + DirectComposition with a
  composition swap chain and no redirection bitmap; SMTC usage patterns.
  https://github.com/wjjkld/dynamic-island-windows
- **Fuwni/dynamic-island-windows "Atoll"** (MIT): the Claude Code hook design (PermissionRequest decision JSON,
  token-protected localhost bridge, marker-based hook install/remove).
  https://github.com/Fuwni/dynamic-island-windows
- **microsoft/PowerToys Awake** (MIT): keep-awake semantics via SetThreadExecutionState.
  https://github.com/microsoft/PowerToys

Crates: `windows`, `windows-core`, `windows-future`, `windows-numerics` (MIT/Apache-2.0, Microsoft),
`serde_json` (MIT/Apache-2.0).
