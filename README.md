# Zelt

A fast, lightweight floating launcher. Press `Alt+Space` anywhere, type, and
act on the result without touching the mouse. It launches your apps and recalls
your clipboard out of the box; plugins in any language add the rest.

Built with Tauri v2, a Rust core and a vanilla TypeScript and CSS frontend.
Source-available for noncommercial use.

## Built in

No plugins needed.

### Application launcher

Type part of an app's name and press `Enter`. Matching is fuzzy, so `ffx` finds
Firefox.

| System | Indexed |
|---|---|
| Linux | `.desktop` entries, including Flatpak and Snap |
| Windows | Start Menu and Program Files shortcuts |
| macOS | `/Applications`, `/System/Applications` and `~/Applications` |

The index is kept in memory and rescanned in the background, so newly installed
apps show up without a restart.

Apps show their own icons where Zelt can read them, and a letter badge
otherwise. On Linux, icons are looked up in the hicolor, Adwaita, Papirus and
Breeze themes and in `pixmaps`, not necessarily in your selected theme.

### Clipboard history

Type `clip` or `cb` to see the last 25 texts you copied, newest first. Add words
to filter (`cb invoice`). `Enter` copies the entry back, ready to paste.

- History lives only in memory: it is never written to disk or sent to plugins,
  and it is gone when Zelt quits.
- Everything copied as text is recorded, **including passwords**. To turn the
  history off, set `"clipboard_history": false` in `user.json`.
- Texts over 64 KiB are skipped.

## Installing plugins

Type this into Zelt:

```
install <owner/repo>
```

1. `Enter` downloads the default branch of `github.com/owner/repo` and checks its
   `manifest.json`. Nothing from the repository runs.
2. Zelt shows the command the plugin will run, which queries it receives and
   the permissions it asks for. **Cancel** is selected by default.
3. Choose **Install and enable**. The plugin works immediately, without a
   restart.

| Type this | To |
|---|---|
| `install <owner/repo>` | Download a plugin and review it |
| `plugins` | List plugins and where they came from |
| `uninstall <plugin-id>` | Remove a plugin you installed, after confirming |

To be installable, a repository must be public and have `manifest.json` at its
root (at most 10 MiB to download, 20 MiB unpacked, and no symbolic links). To
update a plugin, uninstall it and install it again. Bundled plugins cannot be
removed.

Installed plugins live in the `plugins` folder of Zelt's data directory:

| System | Location |
|---|---|
| Linux | `~/.local/share/io.github.zarzmra.zelt/plugins` |
| macOS | `~/Library/Application Support/io.github.zarzmra.zelt/plugins` |
| Windows | `%APPDATA%\io.github.zarzmra.zelt\plugins` |

**A plugin is a program that runs with your account's access**, whatever
permissions it declares. Only install code you trust.

## Highlights

- **Instant to summon.** The window is created hidden at startup, so
  `Alt+Space` only has to show it.
- **Small frontend.** No UI framework and no backdrop blur.
- **Plugins in any language.** JSON lines over stdin and stdout, with each
  plugin in its own process.
- **Keeps running when a plugin fails.** Slow plugins are retried; crashing or
  misbehaving ones are disabled.
- **Safe defaults.** No shell, a cleared environment and declared capabilities.

## Installation

### Download a release

Get the installer for your system from
[GitHub Releases](https://github.com/zarzmra/zelt/releases/latest). No toolchain
is needed.

| System | File | Install |
|---|---|---|
| Debian, Ubuntu | `Zelt_<version>_amd64.deb` | `sudo apt install ./Zelt_<version>_amd64.deb` |
| Other Linux (x86_64) | `Zelt_<version>_amd64.AppImage` | `chmod +x` the file, then run it |
| Windows (x64) | `Zelt_<version>_x64-setup.exe` or `.msi` | Run the installer |
| macOS (Apple Silicon and Intel) | `Zelt_<version>_universal.dmg` | Open it and drag Zelt to Applications |

The installers are not signed with a paid developer certificate yet, so the
system warns you the first time:

- **Windows:** in the SmartScreen dialog, choose **More info**, then
  **Run anyway**.
- **macOS:** try to open Zelt once, then go to **System Settings** >
  **Privacy & Security** and choose **Open Anyway**.

The AppImage needs FUSE 2 (`libfuse2`, or `libfuse2t64` on Ubuntu 24.04 and
newer). The bundled calculator plugin needs Python 3, available as `python3`.

If the Releases page is empty, build from source.

### Build from source

You need:

- A recent stable [Rust](https://www.rust-lang.org/tools/install) toolchain
- Node.js 20 or newer
- The [Tauri system dependencies](https://v2.tauri.app/start/prerequisites/).
  On Debian or Ubuntu:
  `sudo apt install build-essential libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev librsvg2-dev`
- Python 3, only for the bundled calculator plugin

```sh
git clone https://github.com/zarzmra/zelt.git
cd zelt
npm install
npx tauri build
```

Installers are written to `target/release/bundle/`. To run from source instead:

```sh
npx tauri dev
```

## Quick usage

Press `Alt+Space`, then type:

| Type this | To |
|---|---|
| `fire` | Find and launch an application |
| `cb` | Browse your clipboard history |
| `= 2 + 2` | Calculate; `Enter` copies the answer |
| `calc 10 / 4` | The same, with a word trigger |
| `https://example.com` | Open the address in your browser |

| Key | Action |
|---|---|
| `Alt+Space` | Show or hide Zelt |
| `↑` / `↓` | Move the selection |
| `Enter` | Activate the selected result |
| `Esc` | Hide Zelt |

If the system refuses the global shortcut (for example on a Wayland session
without a shortcuts portal), the window opens at startup instead.

## Creating a plugin

A plugin is a directory with a `manifest.json` and a program. Zelt
starts the program on the first matching query and exchanges one JSON object
per line with it.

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
    reply = {"seq": request["seq"], "ok": True, "result": result}
    print(json.dumps(reply), flush=True)
```

Run it, then type `rev hello`:

```sh
ZELT_PLUGINS_DIR="$PWD/my-plugins" npx tauri dev
```

The variable replaces the default plugin directory (`src-tauri/plugins/` in
development). See [CONTRIBUTING.md](CONTRIBUTING.md) for every manifest field,
message, action and limit, and [SPEC.md](SPEC.md) for the design.

## Security

- Entrypoints are argv arrays, never shell strings, and are rejected if they
  contain shell metacharacters.
- Plugins run with a cleared environment (`PATH`, `HOME` and
  `LAUNCHER_PLUGIN_ID`, plus `SystemRoot` on Windows).
- Each request has a timeout and each output stream is capped at 1 MiB.
- `"sandbox": "none"` plugins do not start until their id is listed under
  `confirmed_unsandboxed_plugins` in `user.json`.

**The operating system does not yet confine a plugin's filesystem or network
access.** A plugin can read files and open connections with your user's
permissions, so only install plugins you trust.

## Configuration

`user.json` in the app config directory. All keys are optional.

```json
{
  "hide_on_blur": true,
  "clipboard_history": true,
  "confirmed_unsandboxed_plugins": []
}
```

## Development

To publish a release, set the version in `src-tauri/tauri.conf.json`, commit it,
then push a matching tag:

```sh
git tag v0.1.0
git push origin v0.1.0
```

The [release workflow](.github/workflows/release.yml) builds every installer and
publishes them once all builds succeed.

```sh
npm run build        # bundle the frontend into dist/
cargo test           # unit and plugin protocol tests
npm run typecheck    # type-check the frontend
```

## License and contributing

Zelt is source-available under the
[PolyForm Noncommercial License 1.0.0](LICENSE): you may use, change and share
it for noncommercial purposes. It is not an open source license. For commercial
use, contact [zarzmra](https://github.com/zarzmra).

Contributions are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) first. Pull
requests are merged only once you agree to the
[Contributor License Agreement](CLA.md), which gives zarzmra commercial and
relicensing rights over your contribution.
