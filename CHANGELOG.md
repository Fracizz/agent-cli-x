# Changelog

## Unreleased

- Online upgrade from GitHub releases: `upgrade <peer> --latest` downloads the newest release for the peer's OS/arch, verifies its sha256 and deploys it (peers already on that version are skipped); `self-update [--check]` does the same for this machine.
- New-version reminder: once a day a background process refreshes a cached latest version, and the next command prints a single stderr hint per new version. Disable with `AGENT_CLI_X_NO_UPDATE_CHECK=1`. Downloads honor `HTTPS_PROXY`.

## 0.0.21

- `proxy <peer> -- <command>`: run a local command with its HTTP(S) traffic going out through a peer's network, for slow downloads of releases and dependencies (npm, pnpm, pip, cargo, git over HTTPS, curl). The command's exit code is passed through and one stderr line reports connections and bytes.
- Off by default: the peer owner sets `[policy] net_proxy = true` and restarts `serve`. Loopback, link-local and the peer's own addresses are refused unless `net_proxy_local = true`; `--no-relay` tokens are refused; every target is written to the audit log.
- `init` now writes `net_proxy = false`. Versions before 0.0.21 can't read a `config.toml` that contains `net_proxy`, so don't `upgrade` such a peer with an older binary.

## 0.0.20

- Authorization codes: once every code issued on this machine has expired and no permanent caller token exists (the default token does not count), `serve` stops itself with exit code 0, so the machine is no longer exposed and service managers leave it stopped. Renew with `token rotate <name>` before expiry to keep it running.

## 0.0.19

- `workspace add` keeps the previous sole workspace as the default (writes `default_workspace`) when a second one is added without `--default`.
- One-off access: `token add <name> [--code]` on a machine that was never initialized runs `init` with defaults first (JSON: `"initialized": true`). `token add` / `token rotate` warn when the local `serve` is not running (JSON: `"serve": "not_running"`).
- Firewall works out of the box: `serve` checks the inbound rule once at startup and, when it is missing, adds it if running as admin/root (Windows: per-program rule `agent-cli-x`; Linux: the listen port in ufw/firewalld); otherwise it prints one line with the command to run (background launcher on stderr, JSON: `firewall`, `firewall_hint`). `AGENT_CLI_X_FIREWALL=off` disables this.
- `firewall status|open|close`: check, add (Windows asks for UAC in an interactive terminal; Linux needs root) or remove the rules agent-cli-x added.
- `set-port` reclaims firewall rules: after the switch the rule agent-cli-x added for the old port is removed (Windows: an old per-port `agent-cli-x` rule once the per-program rule exists; Linux: only ports agent-cli-x opened), and a rolled-back or expired switch removes the rule for the new port.

## 0.0.18

- Workspaces work out of the box: with none configured, the user's home directory (`%USERPROFILE%` / `$HOME`) is served as workspace `home` (read/write), so a freshly initialized, authorized machine can be used immediately.
- `workspace add [peer] <name> <dir> [--default] [--allow rcud]` / `workspace remove [peer] <name>`: register or remove a workspace locally or, from any authorized caller, on a peer. `config.toml` is edited with comments kept, validated like `serve` does, and `serve` restarts to apply.
- `stop [--force]`: stop this machine's `serve` (local only); waits until the port is closed, exits 0 if it was not running, background jobs keep running.
- Windows PowerShell 5.1 is started from `%SystemRoot%\System32\WindowsPowerShell\v1.0` when it is missing from `PATH` (previously `exec` failed with `program not found`).
- Clearer errors when a machine has no workspace (exit 102 with the `workspace add` command, plus the config error when serve runs on the last good config).

## 0.0.17

- Pairing commands (`init`, `whoami --pair`, `token add/rotate`) no longer pick a VPN/proxy TUN address (sing-box, Clash, WireGuard, etc.) when the system route goes through it: local interfaces are ranked by gateway, adapter type and name. Other candidate IPs are printed on stderr (JSON: `other_ips`).

## 0.0.16

- Authorization codes: `token add <name> --code [--ttl 4h|8h]` issues a temporary full-access token (default 4h, optional 8h). Expired codes are rejected with exit code 101 and a renewal hint; `token rotate <name> [--ttl ...]` renews one. `token list` shows the expiry.

## 0.0.15

- `peer list [query...]` filters peers by case-insensitive substring of name, node name, IP:port, OS or remark (several terms must all match); exits 1 when nothing matches. Also applies to `--json`.

## 0.0.14

- Detect binary files that contain no NUL bytes (more than 5% unexpected control characters in the first 8KB), so `read` returns the `get` hint instead of garbage and `grep` skips them. Non-UTF-8 text such as GBK is still read as text.

## 0.0.13

- `edit` falls back to a tolerant match (trailing whitespace, smart quotes, dashes, special spaces) when the exact text is not found; only the matched span is replaced and the result carries `fuzzy: true`.
- `write`, `edit` and `rm` on the same file are serialized on the peer, so concurrent edits no longer overwrite each other.
- `write` always creates missing parent directories; `--mkdir` is kept as a hidden no-op.
- `read` accepts several paths (per-file range as `path#START:END`) sharing one 2000-line / 64KB window; `--json` returns `{files, skipped}`.
- `read` on an image downloads it to the local temp directory and prints the path; other binary files get a `get` command in the error.

## 0.0.12

- Add native Windows desktop observation with `desktop windows` and `desktop screenshot`, gated by `policy.desktop_capture` and reported by `info`.
- Support title filters, window IDs and physical-pixel regions; transfer PNG captures directly to a local file without remote capture scripts or image files.
- Bound window listings and screenshot sizes by default, with pagination and explicit `--full` support. Report locked or unavailable desktops with actionable errors.
- Keep Windows desktop pixel conversion compatible with strict Clippy checks on current Rust toolchains. The 0.0.11 release build was cancelled before publication.

## 0.0.10

- Add local peer remarks with `peer add --remark` and `peer set --remark`; show remarks in `peer list` and `info`, including JSON output.
- Allow editing remarks offline, preserve them when re-registering peers, and clear them with `--remark ""`. Remarks are limited to one line and 300 characters (1200 UTF-8 bytes).

## 0.0.8

- Make `serve` default to detached, windowless startup with readiness confirmation, file logs and the original startup error codes. Use `serve --foreground` for debugging and service managers; update existing Task Scheduler/systemd actions to include it. `--background` remains an explicit alias for the default.

## 0.0.7

Fixes for safe file recovery, process supervision and bounded agent output.

- Recheck real paths and CRUD permissions before rollback to reject parent symlink escapes.
- Identify recycle-bin entries by their system identity so repeated deletion of one path cannot restore or purge another version.
- Keep enforcing command timeouts and background-job termination after stdout and stderr close.
- Enforce the 64-connection limit before spawning workers, and authenticate before reading request bodies. Preserve authentication errors during large uploads.
- Retain complete logs for every output cut, including single-line cuts; apply one stdout/stderr budget to ordinary and JSON output.
- Preserve the actual tail of multi-peer output beyond 8MB, and finish rejected frame uploads promptly.
- Bound long-line reads without blocking later lines; provide download instructions for oversized explicit ranges.
- Add byte budgets and stable `--offset` pagination to `ls` and `grep`, with matching JSON continuation fields and `--full` overrides.
- Align the minimum Rust version with locked dependencies and check Rust 1.88 in CI.

Compatibility notes:

- Building from source now requires Rust 1.88 or newer.
- Legacy or ambiguous recycle-bin records return exit 105 and require manual handling in the system recycle bin. Backup metadata remains available.
- Default command output shares its budget across stdout and stderr. `ls`/`grep` pagination requires an upgraded peer; old peers retain basic command support.

Validation: 64 unit tests, 12 end-to-end tests and 6 runtime regressions pass on Linux, together with formatting, strict Clippy, the release build and a Rust 1.88 check of all targets.
