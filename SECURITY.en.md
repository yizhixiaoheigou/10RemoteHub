<p align="right"><a href="SECURITY.md">简体中文</a> | <strong>English</strong></p>

# Security Policy

The current stable release line is `1.1.x` (see GitHub Releases for the latest version); the previous `0.3.x` release `0.3.1` remains as a maintenance baseline. Please specify the exact version number and operating system in any vulnerability report.

**Never post secrets, personal keybindings/text macros, audio recordings, full configs, or logs containing personal file paths in public issues.** A vulnerability report should include affected versions, platforms, minimal reproduction steps, and impact, with sensitive details shared privately.

The app's **Copy Diagnostics for AI** output contains only redacted status fields and error codes; **Export Logs** includes diagnostic state and recent log tails without audio recordings, typed text, or recognized speech. Still, please review exported files before sharing. Config backups and local troubleshooting recordings stay on your machine.

For private disclosure, please submit a report through GitHub's [Report a vulnerability](https://github.com/yizhixiaoheigou/10RemoteHub/security/advisories/new) page (GitHub login required). If the advisory form is temporarily unavailable, please wait for the maintainer to restore it rather than filing a public issue.

Privileged actions (Windows USB receiver / Bluetooth dongle WinUSB takeover, Key Helper and virtual keyboard services, macOS capture helper installation) run only after explicit user confirmation via OS elevation prompts, protect local service IPC with per-host tokens, and can be reverted inside the app or on uninstall. In-app update checks and automatic installer downloads verify the bundled publisher signature (`SHA256SUMS.txt.sig` / `latest.json.sig`), version binding, and SHA-256 digest, and backup imports never overwrite custom update endpoints; unsigned alpha builds do not auto-download and instead direct users to verify and download manually from Releases. Official downloads prefer the official Cloudflare Pages mirror before falling back to GitHub and third-party relay lines (gh-proxy.com, ghfast.top, ghproxy.net); signature and digest checks still apply, so any altered content is rejected. After a vulnerability is reported, we will reproduce, fix, and verify affected platforms before coordinating disclosure.
