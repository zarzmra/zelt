# Security Policy

## Reporting a vulnerability

Please report security issues privately through GitHub's private vulnerability reporting for this repository. Do not open a public issue for a vulnerability until it has been reviewed. Include the Zelt version, your operating system, steps to reproduce, and the impact you observed.

## In scope

- A malicious plugin escaping the limits Zelt declares: shell execution through entrypoints, environment leakage, stream or timeout limits being bypassed.
- Bypassing the install review or the `confirmed_unsandboxed_plugins` confirmation for `"sandbox": "none"` plugins.
- Clipboard history being written to disk or sent to plugins.
- Plugin installation accepting symbolic links, oversized downloads, or repositories without a root `manifest.json`.

## Out of scope

- A plugin you chose to install doing what any program running as your user can do. Plugins are not confined by the operating system yet: they can read files and open network connections with your permissions. Only install code you trust.
- Clipboard history recording passwords while it is enabled. It keeps the last 25 copied texts in memory, skips texts over 64 KiB, and never writes them to disk or sends them to plugins. Everything copied as text is recorded, including passwords, while the history is enabled. Set `"clipboard_history": false` in `user.json` to turn it off.

## Supported versions

Only v0.1.x receives security fixes.

Maintained by zarzmra.
