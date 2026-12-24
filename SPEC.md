# Zelt Technical Specification — Spotlight-Style Floating Launcher

**Project:** cross-platform floating launcher (Spotlight/Alfred style)
**Stack:** Tauri v2 + Rust core + Vanilla TypeScript/CSS frontend
**Trigger:** `Alt+Space` global hotkey
**Constraint:** RAM budget under 40 MB; no heavy frontend frameworks; plugins sandboxed

---

## 1. Overview

The launcher is a frameless, transparent, always-on-top floating bar that appears at the center-top of the screen when the user presses `Alt+Space`. The user types a query; built-in providers and external plugins return result items; the user selects an item to execute an action (copy text, open URL, run command, launch app, etc.).

Design principles:

- **Host is a thin router.** The Rust core owns the window, hotkey, search index, plugin sandbox, and IPC. The frontend only renders and forwards input.
- **Plugins are external processes.** Any language can write a plugin by speaking JSON-over-stdio. The host never `shell=True` executes user-supplied strings.
- **Sandbox by default.** A plugin gets exactly the capabilities declared in its manifest and nothing more.
- **Vanilla frontend.** TypeScript compiled to a single bundle, plain CSS, zero framework runtime. Target < 40 MB RSS at idle.

---

## 2. Goals & Non-Goals

### Goals

- Cross-platform: Windows 10+, macOS 12+, Linux (X11/Wayland).
- Global `Alt+Space` toggle, even when another app is focused.
- Frameless, transparent, opaque floating bar.
- JSON-over-stdio plugin protocol usable from any language.
- Fuzzy-scored results with sub-16 ms render latency on typical hardware.
- Capability-based plugin sandboxing; no arbitrary shell execution.

### Non-Goals (v1)

- Plugin auto-update or remote plugin marketplace.
- In-app settings GUI (config edited as JSON file).
- Indexing of local file contents beyond file names (may use OS APIs).
- Voice input, OCR, or screenshot search.

---

## 3. Architecture

```
┌─────────────────────────────────────────────────────────────┐
│                    OS / Windowing Layer                     │
│  Global hotkey (Alt+Space) → show/hide frameless window     │
└──────────────────────┬──────────────────────────────────────┘
                       │ Tauri IPC (invoke/listen)
┌──────────────┐       ▼      ┌─────────────────────────────┐
│  Frontend    │◄────────────►│      Rust Core (tauri)      │
│  (Vanilla TS)│   commands   │  • main.rs / lib.rs         │
│              │              │  • commands.rs              │
│              │              │  • hotkey.rs                │
│              │              │  • window.rs                │
│              │              │  • search/                  │
│              │              │  • plugin/                  │
│              │              │  • config.rs / security.rs  │
└──────────────┘              └───────────┬─────────────────┘
                                          │ stdio (JSON lines)
                                  ┌───────▼───────┐
                                  │  Plugin proc  │  ← any language
                                  │  (child proc) │  manifest.json
                                  └───────────────┘
```

---

## 4. Plugin System

### 4.1 Manifest Format (`manifest.json`)

Every plugin lives in its own directory under `src-tauri/plugins/<plugin-id>/` and ships a `manifest.json`.

```json
{
  "schema_version": "1",
  "id": "com.example.calculator",
  "name": "Calculator",
  "version": "1.0.0",
  "description": "Evaluate arithmetic expressions.",
  "author": "Name <email@example.com>",
  "entrypoint": ["python3", "main.py"],
  "cwd": ".",
  "language": "python",
  "triggers": ["=", "calc", "math"],
  "keywords": ["calculate", "evaluate", "expression"],
  "capabilities": ["stdio:query", "stdio:execute"],
  "permissions": {
    "network": false,
    "fs_read": [],
    "fs_write": [],
    "env": []
  },
  "timeout_ms": 15000,
  "max_results": 10,
  "sandbox": "strict",
  "icon": "builtin:calculator",
  "min_launcher_version": "1.0.0"
}
```

| Field | Type | Required | Description |
|-------|------|----------|-------------|
| `schema_version` | string | Yes | Manifest schema version ("1"). |
| `id` | string | Yes | Reverse-DNS unique plugin id (e.g. `com.example.calculator`). |
| `name` | string | Yes | Human-readable display name. |
| `version` | string | Yes | SemVer plugin version. |
| `entrypoint` | string[] | Yes | Command + args to launch the plugin. **Never a shell string.** |
| `cwd` | string | No | Working directory; defaults to plugin dir. |
| `language` | string | No | Informational hint (python, node, go, rust, bash...). |
| `triggers` | string[] | No | Prefix tokens that route queries to this plugin (e.g. `=`). |
| `keywords` | string[] | No | Additional match terms for the built-in index. |
| `capabilities` | string[] | No | Declared capabilities the plugin implements. |
| `permissions` | object | No | Capability-based permission grants (see 4.5). |
| `timeout_ms` | u64 | No | Per-call timeout, including `launcher.initialize`; default 15000. |
| `max_results` | u64 | No | Cap on results the host accepts per query. |
| `sandbox` | "strict" \| "none" | No | Sandbox level; default "strict". "none" requires user confirmation. |
| `icon` | string | No | `builtin:<name>`, file path inside plugin dir, or data URI. |
| `min_launcher_version` | string | No | Minimum launcher version required. |

**Validation rules enforced by host:**

- `entrypoint` must be an array; the first element must resolve to an executable. Shell metacharacters (`;`, `|`, `&`, `>`, `<`, backticks, `$()`) inside any element cause rejection.
- `id` must match `^[a-z0-9]([a-z0-9.-]*[a-z0-9])?$`.
- Total manifest size ≤ 64 KB.
- If `sandbox == "none"`, the user must explicitly confirm installation once.

### 4.2 Execution Protocol — JSON-over-stdio

Plugins communicate with the host over standard input/output using **JSON Lines**: one JSON object per line, UTF-8, no trailing commas. The protocol is a small request/response set modeled on JSON-RPC 2.0 semantics but without version field (simpler to parse in any language).

All messages from host to plugin are **requests**; all messages from plugin to host are **responses** or **unsolicited events**. Each request carries an integer `seq`; the matching response echoes `seq`.

#### Transport framing

- Host writes one JSON object + `\n` to plugin `stdin`.
- Plugin writes one JSON object + `\n` to host via `stdout`.
- `stderr` is captured by the host for diagnostics/logs only and is never parsed as protocol.
- A plugin that exits while a request is pending fails that request with `timeout` or `process_exited`.

#### Message envelope

Request (host → plugin):

```json
{
  "seq": 1,
  "method": "launcher.initialize",
  "params": { ... }
}
```

Response (plugin → host):

```json
{
  "seq": 1,
  "ok": true,
  "result": { ... }
}
```

Error response:

```json
{
  "seq": 1,
  "ok": false,
  "error": {
    "code": -32600,
    "message": "Invalid request"
  }
}
```

Error codes (host-defined, plugins encouraged to reuse):

| Code | Meaning |
|------|---------|
| -32700 | Parse error (invalid JSON) |
| -32600 | Invalid request |
| -32601 | Method not found |
| -32602 | Invalid params |
| -32603 | Internal plugin error |
| -32800 | Plugin timeout |
| -32801 | Capability denied |
| -32802 | Plugin not initialized |

### 4.3 Message Reference

#### `launcher.initialize` (host → plugin, mandatory first message)

Sent immediately after the child process starts. Plugin must reply before handling any other method.

Request params:

```json
{
  "protocol_version": "1",
  "launcher_version": "1.0.0",
  "plugin_id": "com.example.calculator",
  "plugin_dir": "/absolute/path/to/plugin",
  "capabilities": ["stdio:query", "stdio:execute"],
  "ui": { "theme": "dark", "scale_factor": 1.5 }
}
```

Response result:

```json
{
  "name": "Calculator",
  "version": "1.0.0",
  "methods": ["launcher.query", "launcher.execute"],
  "triggers": ["=", "calc"],
  "max_results": 10,
  "timeout_ms": 15000
}
```

If the plugin does not respond within `timeout_ms`, the host terminates the process and starts it again on a later query. A reply with `ok: false` fails only that request.

#### `launcher.query` (host → plugin)

Sent when the user's query matches this plugin (by trigger prefix, keyword, or fallback ranking).

Request params:

```json
{
  "query": "= 2 + 2",
  "raw": "= 2 + 2",
  "trigger": "=",
  "cursor": { "line": 1, "column": 6 },
  "limit": 10,
  "session_id": "uuid-v4"
}
```

Response result:

```json
{
  "items": [
    {
      "id": "calc:2+2",
      "title": "2 + 2 = 4",
      "subtitle": "Calculator · press Enter to copy",
      "icon": "builtin:calculator",
      "preview": "4",
      "score": 0.97,
      "keywords": ["2+2", "4"],
      "action": {
        "type": "copy_text",
        "value": "4"
      }
    }
  ]
}
```

The host merges, deduplicates, and re-scores items from all plugins plus built-in providers before rendering.

#### `launcher.execute` (host → plugin)

Sent when the user activates a result item returned by this plugin.

Request params:

```json
{
  "item_id": "calc:2+2",
  "item": { ...full item object... },
  "modifiers": { "shift": false, "ctrl": false, "alt": false },
  "session_id": "uuid-v4"
}
```

Response result: `{ "ok": true }` or an error. The host handles the `action.type` itself unless the plugin declares `action: { "type": "plugin_handle" }`, in which case the plugin is responsible for the side effect (still sandboxed).

#### `launcher.shutdown` (host → plugin)

Sent when the launcher window closes or the plugin is being unloaded. Plugin should clean up and exit within 1 second; host sends SIGTERM then SIGKILL after grace period.

Request params: `{ "reason": "window_closed" }`. No response expected.

#### Unsolicited events (plugin → host, no matching `seq`)

Plugins may push updates without a request:

```json
{
  "event": "launcher.item.update",
  "seq": null,
  "payload": { "item_id": "...", "title": "...", "subtitle": "..." }
}
```

Used for long-running results (e.g. download progress). Host renders update if `item_id` is currently visible.

### 4.4 Result Item Schema

Each item a plugin returns must conform to:

| Field | Type | Required | Description |
|-------|------|----------|-------------|
| `id` | string | Yes | Stable within a session; used for execute routing. |
| `title` | string | Yes | Main line, ≤ 200 chars. |
| `subtitle` | string | No | Second line, ≤ 300 chars. |
| `icon` | string | No | `builtin:<name>`, relative path in plugin dir, or data URI. |
| `preview` | string | No | Rich preview text shown in the detail panel. |
| `score` | f64 | No | 0.0–1.0 relevance; host overrides with its own score if missing. |
| `keywords` | string[] | No | Extra match terms for host-side fuzzy scoring. |
| `action` | object | Yes | See action schema below. |
| `valid` | bool | No | If false, item is shown but grayed out (e.g. prerequisites missing). |

Action schema (`action`):

| `type` | Description | Required fields |
|--------|-------------|-----------------|
| `copy_text` | Copy `value` to clipboard. | `value` (string) |
| `open_url` | Open `url` in default browser. | `url` (string, must be http/https) |
| `launch_app` | Launch application by bundle/app id. | `bundle_id` (string) |
| `run_command` | Run an allow-listed command (see security). | `command` (string array) |
| `paste_text` | Paste `value` into the previously focused window. | `value` (string) |
| `plugin_handle` | Plugin handles activation itself. | none |
| `none` | No-op (informational item only). | none |

The host enforces: `open_url` must be http/https; `run_command` must match an allow-list in `capabilities.json`; shell expansion is performed by the host, never passed to `/bin/sh -c` with plugin data.

### 4.5 Capabilities & Permissions

`capabilities.json` (at `src-tauri/capabilities.json`) defines the global capability registry:

```json
{
  "version": "1",
  "capabilities": [
    { "id": "stdio:query", "description": "Plugin can answer launcher.query" },
    { "id": "stdio:execute", "description": "Plugin can receive launcher.execute" },
    { "id": "fs:read", "description": "Read specific filesystem paths" },
    { "id": "fs:write", "description": "Write specific filesystem paths" },
    { "id": "net:localhost", "description": "TCP/UDP to localhost only" },
    { "id": "shell:allowlist", "description": "Run commands from the host allow-list" },
    { "id": "clipboard:write", "description": "Write to system clipboard" }
  ],
  "command_allowlist": [
    { "id": "open_browser", "cmd": ["xdg-open", "{{url}}"], "platform": "linux" },
    { "id": "open_browser", "cmd": ["open", "{{url}}"], "platform": "darwin" },
    { "id": "open_browser", "cmd": ["rundll32.exe", "url.dll,FileProtocolHandler", "{{url}}"], "platform": "windows" }
  ]
}
```

A plugin's `permissions` block in `manifest.json` may only reference capabilities listed above. The host rejects manifests with unknown capabilities. The `command_allowlist` uses `{{url}}`-style placeholders substituted by the host at execution time — plugin data never reaches a shell.

### 4.6 Sandboxing & Security

Per AGENTS.md: sandbox external plugins; never execute arbitrary shell commands without explicit user confirmation.

- Plugins run as **separate child processes**, never in-process.
- `entrypoint` is executed via `exec` family syscalls with argv array — **no shell invocation**.
- Strict sandbox: plugin can only read its own directory; network disabled; no environment variable inheritance beyond `PATH`, `HOME`, `LAUNCHER_PLUGIN_ID`; stdin/stdout/stderr pipes only.
- "none" sandbox: allowed only after an explicit user confirmation dialog recorded in `src-tauri/config/user.json`.
- Plugin process lifetime is bound to the launcher session; orphaned plugins are reaped on exit.
- All plugin output is size-limited (stdout/stderr ≤ 1 MB per process lifetime); excess causes termination.

### 4.7 Plugin Discovery & Lifecycle

1. Host scans `src-tauri/plugins/*/manifest.json` at startup.
2. Each manifest is validated; invalid plugins are logged and skipped.
3. Plugins are lazily started on first matching query (or at startup if `triggers` is empty and the plugin wants global fallback).
4. On `Alt+Space` hide or quit, host sends `launcher.shutdown` to all running plugins.
5. Plugin crashes do not crash the launcher; the host marks the plugin unavailable for the session. A timeout is not a crash: the plugin is retried on a later query.

### 4.8 Example Plugin Walkthrough

A Python calculator plugin:

`src-tauri/plugins/com.example.calculator/manifest.json` — as in 4.1 with `entrypoint: ["python3", "main.py"]`.

`main.py` (illustrative only — not application code for the launcher):

```python
import json, sys

def handle_init(params):
    return {"methods": ["launcher.query"], "triggers": ["="], "max_results": 5}

def handle_query(params):
    raw = params.get("query", "")
    expr = raw.lstrip("=").strip()
    try:
        value = eval(expr, {"__builtins__": {}}, {})  # plugin-side only
    except Exception:
        return {"items": []}
    return {"items": [{
        "id": f"calc:{expr}",
        "title": f"{expr} = {value}",
        "subtitle": "Calculator",
        "action": {"type": "copy_text", "value": str(value)}
    }]}

while True:
    line = sys.stdin.readline()
    if not line:
        break
    req = json.loads(line)
    seq = req.get("seq")
    method = req.get("method")
    params = req.get("params", {})
    try:
        if method == "launcher.initialize":
            result = handle_init(params)
        elif method == "launcher.query":
            result = handle_query(params)
        else:
            raise ValueError("unknown method")
        sys.stdout.write(json.dumps({"seq": seq, "ok": True, "result": result}) + "\n")
    except Exception as e:
        sys.stdout.write(json.dumps({"seq": seq, "ok": False, "error": {"code": -32603, "message": str(e)}}) + "\n")
    sys.stdout.flush()
```

---

## 5. Window Configuration

### 5.1 `tauri.conf.json` window spec

```json
{
  "tauri": {
    "windows": [
      {
        "label": "main",
        "title": "Zelt",
        "width": 600,
        "height": 120,
        "min_width": 400,
        "min_height": 80,
        "resizable": false,
        "fullscreen": false,
        "decorations": false,
        "transparent": true,
        "always_on_top": true,
        "skip_taskbar": true,
        "focus": true,
        "visible": false,
        "position": { "x": "center", "y": "center-top" },
        "background": "#00000000",
        "accept_first_mouse": true,
        "ignore_cursor_events": false
      }
    ]
  }
}
```

Notes:
- `decorations: false` — frameless (no title bar/borders).
- `transparent: true` — transparent canvas; frontend paints its own backdrop.
- `always_on_top: true` — floats above all other windows.
- `skip_taskbar: true` — no taskbar/dock entry.
- No background blur: the bar is painted opaque to keep GPU cost low on modest hardware.
- `visible: false` — starts hidden; shown only via `Alt+Space`.
- `position: center-top` — centered horizontally, near the top vertically (Spotlight-style). Exact offset defined in `window.rs`.

### 5.2 Global Hotkey: `Alt+Space`

- Registered at the OS level via Tauri's global-shortcut API (or native fallback on Linux where needed).
- Pressing `Alt+Space` when launcher is hidden: show window, focus search input, clear query, show empty-state results.
- Pressing `Alt+Space` when launcher is visible: hide window, clear query.
- Pressing `Escape` when visible: hide window.
- The hotkey works even while another application has focus.
- On macOS, `Alt` maps to the Option key; behavior identical.

### 5.3 Window States & Behavior

| State | Visuals | Interaction |
|-------|---------|-------------|
| Hidden | Not rendered | `Alt+Space` shows |
| Empty | Bar + empty input + hint text | Typing starts search |
| Results | Bar + input + scrollable result list + preview panel | Arrow keys navigate, Enter activates |
| No results | Bar + input + "No results" | Typing refines |

- Search input auto-focuses on show.
- Results list max height caps the window; beyond that the window scrolls internally.
- Window snaps to screen bounds; never renders off-screen.
- DPI-aware: scales with system scale factor.

### 5.4 Cross-Platform Window Notes

| Platform | Taskbar skip | Hotkey caveats |
|----------|--------------|----------------|
| Windows | `skip_taskbar` | Global shortcut via `user32.RegisterHotKey` |
| macOS | `NSApplication.setActivationPolicy(.prohibited)` | Accessibility permissions may be needed for global hotkey |
| Linux (X11) | `_NET_SKIP_TASKBAR` | `xdot` / native global hotkey via `libkeybinder` or similar |
| Linux (Wayland) | `xdg-toplevel` | Global hotkey via compositor portal (fallback: only when focused) |

### 5.5 Built-in Providers

- **Applications.** An in-memory catalog built from `.desktop` entries (Linux), Start Menu and Program Files shortcuts (Windows) or application bundles (macOS). Only the host launches from it, without a shell; plugin `launch_app` actions stay unsupported. Icons are read from common icon themes (Linux), `.icns` files (macOS) or the shell (Windows).
- **Plugin installer.** `install <owner/repo>` downloads the default branch into a staging directory, validates `manifest.json` and shows its command, triggers and permissions. Only an explicit confirmation moves it into the plugins directory and loads it. `plugins` lists, and `uninstall <id>` removes after confirming. These queries never reach plugins. Protocol names keep the `launcher.` prefix for compatibility.
- **Clipboard history.** The last 25 copied texts (at most 64 KiB each), polled every 500 ms and kept in memory. Queries starting with the word `clip` or `cb` are answered by it alone and never reach plugins. Disabled with `clipboard_history: false`.

---

## 6. IPC Contract (Rust Core ↔ Frontend)

Tauri commands exposed to the frontend:

| Command | Direction | Params | Returns |
|---------|-----------|--------|---------|
| `zelt.show` | core → frontend (invoke) | none | `{ ok }` |
| `window.hide` | invoke | none | `{ ok }` |
| `search.query` | invoke | `{ query: string }` | `{ items: Item[], session_id: string }` |
| `search.activate` | invoke | `{ item_id: string, session_id: string, modifiers: {...} }` | `{ ok }` |
| `plugin.list` | invoke | none | `{ plugins: PluginMeta[] }` |
| `config.read` | invoke | none | `{ config: UserConfig }` |
| `config.write` | invoke | `{ key, value }` | `{ ok }` |

Frontend-to-core events (listen):

- `search.input` — emitted on every keystroke (debounced 50 ms).
- `window.blur` — hide when focus lost (optional, configurable).

All data crosses the boundary as serde JSON; frontend types are generated to match Rust structs (or hand-kept in sync).

---

## 7. Folder Structure

```
zelt/                                  # repository root
├── AGENTS.md                          # project rules (read-only)
├── SPEC.md                            # this specification
├── README.md
├── LICENSE
├── .gitignore
├── Cargo.toml                         # workspace root
├── Cargo.lock
├── package.json                       # frontend build scripts (no framework runtime)
├── tsconfig.json
├── tailwind.config.js                 # optional, utility CSS only
├── postcss.config.js
│
├── src-tauri/                         # Rust core
│   ├── Cargo.toml
│   ├── tauri.conf.json                # Tauri v2 config (windows, permissions, allowlist)
│   ├── capabilities.json              # plugin capability registry (section 4.5)
│   ├── build.rs                       # optional build steps
│   ├── src/
│   │   ├── main.rs                    # Tauri entrypoint, window + hotkey setup
│   │   ├── lib.rs                     # core library exports
│   │   ├── commands.rs                # Tauri command handlers (IPC)
│   │   ├── hotkey.rs                  # global Alt+Space registration per OS
│   │   ├── window.rs                  # window creation, show/hide, positioning
│   │   ├── config.rs                  # user config read/write (JSON file)
│   │   ├── security.rs                # capability enforcement, allowlist checks
│   │   ├── search/
│   │   │   ├── mod.rs
│   │   │   ├── index.rs               # in-memory index of built-ins + plugin keywords
│   │   │   ├── scorer.rs              # fuzzy scoring (≤16 ms target)
│   │   │   └── provider.rs            # built-in providers (apps, files, calculator...)
│   │   ├── plugin/
│   │   │   ├── mod.rs
│   │   │   ├── manifest.rs            # manifest parsing + validation
│   │   │   ├── protocol.rs            # JSON-over-stdio framing + message types
│   │   │   ├── sandbox.rs             # process sandboxing (strict/none)
│   │   │   └── manager.rs             # plugin lifecycle (start/query/shutdown/reap)
│   │   └── tui.rs                     # optional CLI fallback
│   │
│   ├── plugins/                       # installed plugins (one dir per plugin id)
│   │   └── com.example.calculator/
│   │       ├── manifest.json
│   │       └── main.py                # plugin source (any language)
│   │
│   └── src-tauri.conf.json            # (if needed) secondary config
│
├── src/                               # frontend (Vanilla TypeScript + CSS)
│   ├── index.html                     # shell HTML, loads main.ts
│   ├── main.ts                        # entrypoint, Tauri IPC bindings
│   ├── app.ts                         # app state, show/hide orchestration
│   ├── search-input.ts                # input handling, debounce, hotkeys (Enter/Esc/arrows)
│   ├── results-list.ts                # render result list, keyboard navigation
│   ├── preview-panel.ts               # item detail preview
│   ├── renderer.ts                    # DOM rendering, score-based sorting
│   ├── styles.css                     # all styling; opaque bar on a transparent window
│   ├── icons/                         # SVG icons (builtin:<name> resolution)
│   └── types.ts                       # shared TS types mirroring Rust structs
│
├── tests/
│   ├── plugin_protocol/               # protocol conformance fixtures
│   └── window/                        # window config tests
│
└── target/                            # build output (gitignored)
```

**Plugin directory rule:** one plugin = one directory under `src-tauri/plugins/<id>/`. The directory must contain `manifest.json`; all other files are plugin-owned. The host treats the directory as the plugin's `cwd` and its only readable filesystem scope (strict sandbox).

---

## 8. Build, Packaging & Distribution

- **Tauri v2** with the `tauri` crate and `tauri-build` macro.
- Frontend bundled with esbuild/tsc into a single JS + CSS artifact placed in `src-tauri/gen/` or per `tauri.conf.json` `distDir`.
- Global shortcut `Alt+Space` requires the `global-shortcut` capability in `tauri.conf.json`.
- Window transparency requires OS-specific feature flags handled in `window.rs`.
- Distribution: `.msi`/`.exe` (Windows), `.dmg` (macOS), `.deb`/`.AppImage` (linux).
- Signing/notarization handled at release time, outside this spec.

---

## 9. Security Model

1. **No arbitrary shell execution.** `entrypoint` is an argv array executed directly. Commands from plugins run only through the host's `command_allowlist` with placeholder substitution.
2. **Capability-based sandbox.** Plugins declare capabilities in the manifest; unknown or undeclared capabilities are denied. `sandbox: "none"` requires explicit user confirmation persisted to config.
3. **Input validation.** All plugin JSON is parsed with strict schema validation; malformed lines disconnect the plugin.
4. **Resource limits.** Per-plugin timeouts (default 15 s), stdout/stderr caps (1 MB), max result count per query.
5. **No secret leakage.** Environment passed to plugins is minimized; user secrets never flow into plugin `stdin`.
6. **Frontend CSP.** The webview loads only local assets; no remote code execution.

---

## 10. Performance & RAM Budget

Target idle RSS < 40 MB:

- Rust core: minimal dependency set (tauri, serde, serde-json, notify maybe, fuzzy-matcher).
- Frontend: zero framework runtime; vanilla TS compiled to ~50–100 KB JS.
- Plugin processes: each plugin pays its own interpreter cost; the host does not preload all plugins.
- Search index: in-memory, rebuilt on config change; queries debounced at 50 ms.
- UI: 60 fps target; result list virtualized only if > 200 items (not expected in v1).

---

## 11. Open Questions (deferred, not blocking v1)

- Plugin auto-update / signed manifest verification.
- Remote plugin subscriptions.
- File-content indexing (requires OS file-watcher integration).
- Theme switching beyond dark/light (config only in v1).
