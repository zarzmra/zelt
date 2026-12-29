# Zelt

![License: PolyForm Noncommercial](https://img.shields.io/badge/license-PolyForm%20Noncommercial-171717) ![Rust](https://img.shields.io/badge/Rust-core-171717) ![Tauri v2](https://img.shields.io/badge/Tauri-v2-171717) ![Cross-platform](https://img.shields.io/badge/cross--platform-Linux%20%7C%20Windows%20%7C%20macOS-171717)

Your desktop should answer at the speed you type. Zelt is a floating launcher for people who live on the keyboard: press `Alt+Space`, find an app or something you copied, and act without reaching for the mouse. When the built-ins are not enough, extend it with a plugin in the language you already know.

## Why Zelt?

- **Lightweight for real** — Built with Rust and Tauri v2, without Electron or a UI framework, so the launcher stays out of the way until you summon it.
- **Plugins in any language** — Write Python, Node, bash, or anything that can read and write JSON lines over stdin/stdout. No proprietary SDK to learn first.
- **Private clipboard history** — Your last copied texts stay in memory only, never on disk and never sent to plugins, then disappear when Zelt quits.
- **Safe defaults** — Plugins run in separate processes with no shell, a cleared environment, and declared capabilities, so extending Zelt does not mean handing it your whole system.

## Quick Start

**1. Download Zelt** for your system from [GitHub Releases](https://github.com/zarzmra/zelt/releases): `.deb` or AppImage for Linux, `.exe` or `.msi` for Windows, and `.dmg` for macOS. No toolchain required.

**2. Install it** the usual way: open the package on Linux or Windows, or drag Zelt to Applications on macOS.

**3. Press `Alt+Space` and start typing.**

| Type | To |
| --- | --- |
| `fire` | Find and launch Firefox |
| `cb` | Browse your clipboard history |
| `= 2 + 2` | Calculate, then press `Enter` to copy the answer |

The installers are not signed with a paid developer certificate yet, so Windows SmartScreen and macOS Gatekeeper warn the first time. On Windows, choose **More info**, then **Run anyway**. On macOS, open Zelt once, then go to **System Settings** > **Privacy & Security** and choose **Open Anyway**. The AppImage needs FUSE 2. If the Releases page is empty, build from source below.

## Plugins in 30 seconds

A plugin is a program in any language that exchanges one JSON object per line with Zelt over stdin and stdout. Zelt sends the query, the plugin replies with results and actions. Each plugin runs in its own process, so a slow or crashing plugin does not take the launcher down with it. If you can print a line of JSON, you can write a Zelt plugin.

## Usage

Press `Alt+Space`, then type:

| Type this | To |
| --- | --- |
| `fire` | Find and launch an application |
| `cb` or `clip` | Browse your clipboard history; add words to filter, e.g. `cb invoice` |
| `= 2 + 2` | Calculate; `Enter` copies the answer |
| `calc 10 / 4` | The same, with a word trigger |
| `https://example.com` | Open the address in your browser |
| `install <owner/repo>` | Download a plugin from GitHub and review it before enabling |
| `plugins` | List plugins and where they came from |
| `uninstall <plugin-id>` | Remove a plugin you installed, after confirming |

| Key | Action |
| --- | --- |
| `Alt+Space` | Show or hide Zelt |
| `↑` / `↓` | Move the selection |
| `Enter` | Activate the selected result |
| `Esc` | Hide Zelt |

Application matching is fuzzy, so `ffx` finds Firefox. Linux indexes `.desktop` entries including Flatpak and Snap, Windows indexes Start Menu and Program Files shortcuts, and macOS indexes `/Applications`, `/System/Applications`, and `~/Applications`. The index is kept in memory and rescanned in the background, so newly installed apps show up without a restart. Apps show their own icons where Zelt can read them, and a letter badge otherwise.

Clipboard history keeps the last 25 texts you copied, newest first. `Enter` copies an entry back, ready to paste. History lives only in memory: it is never written to disk or sent to plugins, and it is gone when Zelt quits. Everything copied as text is recorded, **including passwords**; set `"clipboard_history": false` in `user.json` to turn it off. Texts over 64 KiB are skipped.

If the system refuses the global shortcut (for example on a Wayland session without a shortcuts portal), the window opens at startup instead.

## Build from source

You need a recent stable Rust toolchain, Node.js 20 or newer, the Tauri system dependencies, and Python 3 for the bundled calculator plugin. On Debian or Ubuntu:

```bash
sudo apt install build-essential libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev librsvg2-dev
git clone https://github.com/zarzmra/zelt.git
cd zelt
npm install
npx tauri build
```

Installers are written to `target/release/bundle/`. To run from source instead:

```bash
npx tauri dev
```

## Architecture & Security

Zelt is built with Tauri v2, a Rust core, and a vanilla TypeScript and CSS frontend. The window is created hidden at startup, so `Alt+Space` only has to show it. There is no UI framework and no backdrop blur.

- Entrypoints are argv arrays, never shell strings, and are rejected if they contain shell metacharacters.
- Plugins run with a cleared environment (`PATH`, `HOME`, and `LAUNCHER_PLUGIN_ID`, plus `SystemRoot` on Windows).
- Each request has a timeout and each output stream is capped at 1 MiB.
- Slow plugins are retried; crashing or misbehaving ones are disabled.
- `"sandbox": "none"` plugins do not start until their id is listed under `confirmed_unsandboxed_plugins` in `user.json`.

**The operating system does not yet confine a plugin's filesystem or network access.** A plugin runs with your account's access, whatever permissions it declares, so only install code you trust. See [SECURITY.md](SECURITY.md).

Configuration lives in `user.json` in the app config directory. All keys are optional: `hide_on_blur`, `clipboard_history`, and `confirmed_unsandboxed_plugins`.

## Plugin system

A plugin is a directory with a `manifest.json` and a program. Zelt starts the program on the first matching query and exchanges one JSON object per line with it.

`my-plugins/com.example.reverse/manifest.json`:

```json
{
  "schema_version": "1",
  "id": "com.example.reverse",
  "name": "Reverse",
  "version": "1.0.0",
  "entrypoint": ["python3", "main.py"],
  "triggers": ["rev"],
  "capabilities": ["stdio:query"]
}
```

`my-plugins/com.example.reverse/main.py`:

```python
import json
import sys

for line in sys.stdin:
    request = json.loads(line)
    method, params = request["method"], request["params"]
    if method == "launcher.shutdown":
        break
    result = {"methods": ["launcher.query"]}
    if method == "launcher.query":
        text = params["query"][len(params["trigger"]):].strip()[::-1]
        item = {"id": "reverse", "title": text,
                "action": {"type": "copy_text", "value": text}}
        result = {"items": [item] if text else []}
    print(json.dumps({"seq": request["seq"], "ok": True, "result": result}), flush=True)
```

Run it with `ZELT_PLUGINS_DIR="$PWD/my-plugins" npx tauri dev`, then type `rev hello`. Install from GitHub with `install <owner/repo>`: public repository, root `manifest.json`, at most 10 MiB to download and 20 MiB unpacked, no symbolic links, review before enabling. Installed plugins live in the `plugins` folder of Zelt's data directory: `~/.local/share/io.github.zarzmra.zelt/plugins` on Linux, `~/Library/Application Support/io.github.zarzmra.zelt/plugins` on macOS, and `%APPDATA%\io.github.zarzmra.zelt\plugins` on Windows. See [CONTRIBUTING.md](CONTRIBUTING.md), [SPEC.md](SPEC.md), and [SECURITY.md](SECURITY.md).

## License

Zelt is source-available under the PolyForm Noncommercial License 1.0.0. It is not an open source license. For commercial use, contact zarzmra. Pull requests are merged only once you agree to the Contributor License Agreement, which gives zarzmra commercial and relicensing rights over your contribution.

Built by zarzmra.
