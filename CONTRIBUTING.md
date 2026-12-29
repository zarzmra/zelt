# Contributing to Zelt

You need a recent stable Rust toolchain, Node.js 20 or newer, the Tauri system dependencies, and Python 3 for the bundled calculator plugin. On Debian or Ubuntu:

```bash
sudo apt install build-essential libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev librsvg2-dev
```

```bash
git clone https://github.com/zarzmra/zelt.git
cd zelt
npm install
npx tauri dev
npx tauri build
```

Test a plugin with `ZELT_PLUGINS_DIR="$PWD/my-plugins" npx tauri dev`. Before a pull request, run the existing npm scripts and `cargo test` inside `src-tauri`.

Rules: one focused change per pull request; vanilla TypeScript and CSS, no UI framework; entrypoints are argv arrays, never shell strings; do not weaken stream, size, or timeout limits.

By submitting a pull request, you agree to the Contributor License Agreement: you grant zarzmra the right to use, modify, distribute, sublicense, and relicense your contribution, including commercially. You keep ownership of your contribution.

See [SPEC.md](SPEC.md) and [SECURITY.md](SECURITY.md).

— zarzmra
