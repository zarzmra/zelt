# Launcher

A Spotlight-style floating launcher. Press `Alt+Space` anywhere, type, pick a
result with the keyboard. Built with Tauri v2, a Rust core and a vanilla
TypeScript/CSS frontend (no framework). See [SPEC.md](SPEC.md) for the design.

## Requirements

- Rust (stable) and the [Tauri system dependencies](https://v2.tauri.app/start/prerequisites/)
  (on Linux: `webkit2gtk-4.1`, `libsoup-3.0`, GTK 3)
- Node.js 20+
- Python 3, only for the bundled example plugin

## Develop

```sh
npm install
npm run build        # bundle the frontend into dist/
cargo check          # type-check the Rust workspace
cargo test           # unit tests + plugin protocol conformance tests
npm run typecheck    # type-check the frontend
npx tauri dev        # run the app
npx tauri build      # produce installers
```

## Keyboard

| Key         | Action                                  |
|-------------|-----------------------------------------|
| `Alt+Space` | Show or hide the launcher (global)      |
| `↑` / `↓`   | Move the selection (wraps around)       |
| `Enter`     | Activate the selected result (a copy shows "Copied" first) |
| `Esc`       | Hide the launcher                       |

If the OS refuses the global shortcut (for example on a Wayland session without
a shortcuts portal), the launcher shows its window at startup instead of
staying invisible.

## Plugins

A plugin is a directory under `src-tauri/plugins/<id>/` containing a
`manifest.json` and whatever the plugin needs. The host starts it as a child
process on the first matching query and talks to it with JSON lines on
stdin/stdout. The full protocol is in SPEC.md section 4; `plugins/com.example.calculator`
is a working example (`= 2 + 2`, `calc 10 / 4`).

Set `LAUNCHER_PLUGINS_DIR` to load plugins from another directory.

### Security notes

- Entrypoints are argv arrays, never shell strings, and are rejected if they
  contain shell metacharacters.
- Plugins run with a cleared environment (`PATH`, `HOME`, `LAUNCHER_PLUGIN_ID`
  only), the plugin directory as working directory, a per-call timeout, a
  1 MB cap on each output stream, and are killed and disabled on any protocol
  violation. A plugin that only times out is killed and retried on the next
  query.
- **Not yet implemented:** operating-system level confinement of a plugin's
  filesystem and network access. A plugin you install can still read files and
  open sockets with your user's permissions. Only install plugins you trust.
- `sandbox: "none"` plugins do not start until their id is listed under
  `confirmed_unsandboxed_plugins` in `user.json` (in the app config directory).

## Configuration

`user.json` in the app config directory (all keys optional):

```json
{
  "hide_on_blur": true,
  "confirmed_unsandboxed_plugins": []
}
```
