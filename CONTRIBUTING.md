# Contributing

Thanks for your interest in Zelt. This guide covers how to build a plugin
and how to send changes to the project.

## License and CLA

The project is source-available under the
[PolyForm Noncommercial License 1.0.0](LICENSE). Before a pull request can be
merged you must agree to the [Contributor License Agreement](CLA.md), which
gives zarzmra commercial and relicensing rights over your contribution. Add this
sentence to the pull request description:

> I have read CLA.md and I agree to it.

## Building a plugin

A plugin is a program that reads one JSON request per line on stdin and writes
one JSON response per line on stdout. Any language works.
[SPEC.md](SPEC.md) section 4 describes the protocol design; this guide
describes what Zelt does today.

### 1. Create the files

```
my-plugins/
└── com.example.reverse/
    ├── manifest.json
    └── main.py
```

`manifest.json`:

```json
{
  "schema_version": "1",
  "id": "com.example.reverse",
  "name": "Reverse",
  "version": "1.0.0",
  "description": "Reverses text.",
  "entrypoint": ["python3", "main.py"],
  "triggers": ["rev"],
  "capabilities": ["stdio:query"],
  "sandbox": "strict"
}
```

`main.py`:

```python
import json
import sys


def handle(method, params):
    if method == "launcher.initialize":
        return {"methods": ["launcher.query"]}
    text = params["query"][len(params["trigger"]):].strip()
    if not text:
        return {"items": []}
    result = text[::-1]
    return {
        "items": [
            {
                "id": "reverse",
                "title": result,
                "subtitle": "Press Enter to copy",
                "action": {"type": "copy_text", "value": result},
            }
        ]
    }


for line in sys.stdin:
    request = json.loads(line)
    if request["method"] == "launcher.shutdown":
        break
    result = handle(request["method"], request["params"])
    print(json.dumps({"seq": request["seq"], "ok": True, "result": result}), flush=True)
```

### 2. Run it

```sh
ZELT_PLUGINS_DIR="$PWD/my-plugins" npx tauri dev
```

Press `Alt+Space` and type `rev hello`. The variable replaces the default
directory, so copy the calculator into `my-plugins` too if you want both.
Without the variable, debug builds load `src-tauri/plugins/`.

### Share it

Put `manifest.json` at the root of a public GitHub repository. Anyone can then
type `install owner/repo` in Zelt, review what it asks for and enable it. A
script named directly in `entrypoint` (such as `./run.sh`) must be committed
with its executable bit. The `id` must not clash with an installed plugin.

### Manifest fields

| Field | Required | Notes |
|---|---|---|
| `schema_version` | yes | Always `"1"`. |
| `id` | yes | Unique. Lowercase letters, digits, `.` and `-`; starts and ends with a letter or digit. |
| `name`, `version` | yes | `version` is `MAJOR.MINOR.PATCH`. |
| `entrypoint` | yes | Argv array, run without a shell. Shell metacharacters are rejected. |
| `triggers` | no | Query prefixes, without spaces. A word such as `rev` must be followed by a space or end the query; a symbol such as `=` matches any prefix. With no triggers the plugin receives every query. |
| `capabilities` | no | `stdio:query` to receive queries, `stdio:execute` to receive `launcher.execute`. The full list is in `src-tauri/capabilities.json`. |
| `timeout_ms` | no | Limit for each request, including startup. Default 15000. |
| `max_results` | no | Items kept per query. Default 10. |
| `cwd` | no | Relative path inside the plugin directory. |
| `sandbox` | no | `"strict"` (default) or `"none"`, which the user must confirm in `user.json`. |
| `min_launcher_version` | no | Oldest Zelt version that can load the plugin. |

The manifest may be at most 64 KiB. Invalid plugins are skipped and the reason
is printed to the Zelt log.

### Requests and responses

| Method | Reply |
|---|---|
| `launcher.initialize` | `{"methods": [...]}`, listing what you implement. |
| `launcher.query` | `{"items": [...]}`. Params include `query`, `trigger`, `limit` and `session_id`. |
| `launcher.execute` | Sent for `plugin_handle` items. Params include `item_id`, `item` and `modifiers`. |
| `launcher.shutdown` | No reply. Exit within one second. |

Echo the request's `seq` in every reply. To report a failure, send
`{"seq": 3, "ok": false, "error": {"code": -32603, "message": "..."}}`; this
fails only that request.

Each item needs `id` (1 to 256 bytes), `title` (1 to 200 characters) and
`action`. `subtitle` (up to 300 characters), `icon` (a `data:image/...` URI),
`score` (0 to 1) and `valid` are optional. Items that break these rules are
dropped.

| Action | Fields | Effect |
|---|---|---|
| `copy_text` | `value` | Copies the value to the clipboard. |
| `open_url` | `url` | Opens an `http` or `https` URL. |
| `plugin_handle` | none | Calls `launcher.execute`; needs `stdio:execute`. |
| `none` | none | Informational row. |

`launch_app`, `run_command` and `paste_text` are accepted but not yet
supported: activating them shows an error.

### Lifecycle and limits

- A plugin starts on the first query routed to it and is shut down when the
  Zelt window hides, so keep startup cheap.
- A timeout kills the process; a later query starts it again.
- A crash, a line on stdout that is not a valid message, or more than 1 MiB on
  stdout or stderr disables the plugin until Zelt restarts. The limit
  counts everything written while the process runs.
- Use stderr for logs and flush stdout after every reply.
- The environment holds only `PATH`, `HOME` and `LAUNCHER_PLUGIN_ID`
  (plus `SystemRoot` on Windows).

### Security

The operating system does not yet confine a plugin's file or network access, so
users have to trust what they install. Declare only the capabilities you need,
and never pass query text to a shell or to `eval`.

## Contributing to Zelt

### Setup

See the requirements in [README.md](README.md), then:

```sh
npm install
npm run build
cargo test
npm run typecheck
```

### Project rules

- Write code, comments, commit messages and documentation in clear English.
- Keep memory use low (the target is under 40 MB of RAM). Use vanilla
  TypeScript and CSS, with no frontend frameworks.
- Keep plugins sandboxed, and never run shell commands without explicit user
  confirmation.
- Do not add `Co-authored-by` trailers or tool attribution to commits, code or
  documentation.

### Pull requests

1. Open an issue first for large changes or new dependencies.
2. Branch from `main` and keep each pull request to one topic.
3. Add or update tests for behavior changes.
4. Use commit subjects such as `feat:`, `fix:`, `perf:`, `docs:` or `chore:`.
5. Make sure `cargo test`, `npm run typecheck` and `npm run build` pass.
6. Include the CLA sentence in the description.
