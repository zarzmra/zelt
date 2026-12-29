# Zelt Plugin Protocol

## Manifest

`manifest.json` fields: `schema_version` (`"1"`), `id`, `name`, `version`, `entrypoint` (argv array, never a shell string), `triggers`, `capabilities`, and optional `sandbox`.

## Transport

Each plugin runs in its own process with a cleared environment (`PATH`, `HOME`, `LAUNCHER_PLUGIN_ID`, plus `SystemRoot` on Windows) and exchanges one JSON object per line over stdin and stdout. Requests carry `seq`, `method`, and `params`; replies carry the same `seq`, `ok`, and `result`.

## Methods

- `launcher.query` — params include `query` and the matched `trigger`. The result contains `items`, each with `id`, `title`, and an `action`. The confirmed action type is `copy_text`, with a `value`.
- `launcher.shutdown` — the plugin should exit.

## Limits and lifecycle

Each request has a timeout (see source), and each output stream is capped at 1 MiB. Slow plugins are retried; crashing or misbehaving plugins are disabled. `"sandbox": "none"` plugins start only if their id is listed under `confirmed_unsandboxed_plugins` in `user.json`. The operating system does not confine plugin filesystem or network access yet.

## Remote installation

`install <owner/repo>`: public GitHub repository, root `manifest.json`, at most 10 MiB to download and 20 MiB unpacked, no symbolic links, manual review before enabling.

— zarzmra
