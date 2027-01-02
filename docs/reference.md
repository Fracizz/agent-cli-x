# agent-cli-x reference

**English** · [简体中文](reference.zh-CN.md) · [Back to README](../README.md)

Every command, limit, configuration field and security rule. For an introduction, start with the [README](../README.md).

[Setup notes](#setup-notes) · [How it works](#how-it-works) · [Commands](#commands) · [Multiple machines](#multiple-machines) · [Configuration](#configuration) · [Security model](#security-model) · [Start at boot (recommended)](#start-at-boot-recommended) · [Exit codes](#exit-codes)

## Setup notes

- **Workspaces.** Without `--workspace`, the host's home directory is served as workspace `home` (read/write), so an authorized caller can work right away. To register more directories, run `agent-cli-x workspace add proj /home/me/proj --default` on the host, or `agent-cli-x workspace add build-01 proj /home/me/proj --default` from an authorized caller. Either way, `config.toml` is edited with its comments kept, validated the way `serve` does it, and `serve` is restarted. No hand-editing is needed. Workspace names need at least 2 characters. Once any workspace is configured, the automatic `home` workspace goes away.
- **Pairing.** Check the fingerprint on the host with `agent-cli-x fingerprint` before using it on the caller. `build-01` in the examples is the peer name from the pairing command; use the name you registered if it differs. A managed host can print its original pairing command again with `agent-cli-x whoami --pair`.
- **Multiple interfaces.** With a wildcard listener, invitations prefer LAN IPv4 addresses, including external Hyper-V switches. Automatic selection skips recognized proxy adapters. VPN and /32 addresses have lower priority. The optional trailing `--fallback 10.0.0.2,10.0.0.3` lists up to three backup IPv4 addresses using the same port. Share these addresses only with trusted callers. Binding a specific IP produces a single-address invitation.
- **Missing address.** Replace `peer-ip.invalid` with a reachable IP for the peer, keeping the port. If both machines have joined the same hub and the peer allows relay, you can also replace the entire address (including the port) with `hub://` and remove any trailing `--fallback` option and its value.
- **Connection attempts.** Before connecting, `peer add` removes duplicates and skips non-loopback IPv4 addresses assigned to the caller. If all addresses point to the caller, it exits with 110 without registering a peer. Explicit loopback addresses still work for port forwarding. Multi-address pairing requires a fingerprint. The caller checks the same fingerprint on every attempt before sending a token. TCP connect and TLS reads each have a three-second timeout per address. The caller tries the next address only on connection failure before the request. A fingerprint mismatch or authorization failure stops pairing. Only the working address is saved. For older CLI versions, remove the trailing `--fallback` option and its value and select the desired primary address. The desktop app can copy a single address directly.
- **One-off access.** You can skip `init`: `agent-cli-x token add guest --code` initializes the machine with defaults if needed, and warns when `serve` is not running yet.
- **Background service.** `serve` starts in the background by default and survives closing the terminal. It prints the PID after the listener is ready (`--json`: `{"pid":1234}`). Use `serve --foreground` for troubleshooting or service managers. Logs live in `~/.agent-cli-x/serve-logs/`.
- **Building from source** requires Rust 1.88 or newer. For dependencies, prefer a trusted crates.io mirror for the build machine via Cargo's source-replacement configuration. Use crates.io if no suitable mirror is available. Run `cargo build --locked --release` and put `target/release/agent-cli-x(.exe)` on your `PATH`. On Windows that can be `%USERPROFILE%\bin` added to the user `Path`; on Linux, `install -m 755 target/release/agent-cli-x ~/.local/bin/`. Having it on `PATH` lets agents call it from any working directory.

## How it works

```text
Caller (Codex, Claude Code, or shell) → agent-cli-x → pinned TLS → agent-cli-x serve → project
```

Each host can run the same binary as a client and server. Pairing authorises a caller in one direction. See [Multiple machines](#multiple-machines) to set up access in both directions.

- **One binary, both roles.** Every machine runs `agent-cli-x serve`, and every machine can call its peers.
- **Lightweight.** Synchronous std + rustls, no async runtime, no OpenSSL. Short-lived HTTPS request per call.
- **Machine identity.** Every node has a configurable `node_name` and a random short `node_id` (6 hex chars), so agents know exactly which machine they are talking to.
- **Built for agents.** Exit codes pass through, long output is trimmed to head/tail (also with `--json`) with the full log saved locally, `read` and `ls` return bounded windows by default (several files per `read`), `edit` with exact match first and a whitespace/quote-tolerant fallback, `rollback`.
- **Many machines.** Run one command on several peers at once (`exec A,B,C` / `@all`), issue a separate revocable token per caller, push upgrades remotely, and check everything with `doctor`.
- **Guard rails.** Token auth, self-signed TLS with fingerprint pinning, workspace allow-list, path deny-list, command deny-list, automatic backups, audit log.

## Commands

| Command | Purpose |
|---|---|
| `init` / `serve [--foreground]` / `whoami [--pair]` / `fingerprint` | set up, run in background by default and identify this machine; `serve --check` only validates `config.toml` and the certificate (run it after editing the config by hand) |
| `stop [--force]` | stop this machine's `serve` (local only: a peer can't be stopped remotely because nothing could start it again; use `restart`). Waits until the port is closed; exits 0 if it wasn't running. Background jobs keep running; `--force` is only needed under systemd without `KillMode=process`, where stopping would kill them |
| `workspace add [peer] <name> <dir> [--default] [--allow rcud]` / `workspace remove [peer] <name>` | register or remove a directory callers may access, on this machine or (with a peer name) on that peer. Any authorized caller may do this remotely. Edits `config.toml` keeping comments, validates it, then restarts `serve` (`--force` as for `restart`). With no workspace configured, the user's home directory is served as `home`. Adding a second workspace without `--default` writes the first one as `default_workspace`, so unprefixed paths keep working. `--allow` writes a `[[policy.paths]]` rule `<name>:`, needed for workspaces under a read-only preset such as `C:/`. `remove` also drops the default setting and the `<name>:` rules |
| `doctor [--no-peers]` | check config, local service, start at boot, firewall, peers and their versions |
| `firewall status\|open\|close` | inbound firewall rule for this machine. `serve` checks it once at startup: when the rule is missing it adds it if running as admin/root, otherwise prints one line with the command to run. `open` adds it by hand (Windows: a per-program rule `agent-cli-x`, valid for any port and across restarts and upgrades; asks for UAC in an interactive terminal. Linux: allows the listen port in ufw/firewalld, needs root: `sudo agent-cli-x firewall open --port N`). `close` removes what agent-cli-x added. Set `AGENT_CLI_X_FIREWALL=off` to keep `serve` from touching the firewall |
| `autostart status\|enable\|disable` | start `serve` at boot (Windows scheduled task, for the current user). `enable` registers or repairs the task and needs one UAC prompt; `--firewall` adds the inbound rule with the same prompt. Without an interactive terminal it prints the command to run instead, unless `--uac` is given. `--hub` manages `hub serve` instead: `enable --hub` also starts it, `disable --hub` stops it. On Linux see [Start at boot](#start-at-boot-recommended) |
| `token add\|list\|set\|remove\|rotate` | per-caller tokens for this machine (`rotate default` replaces the config token); `add <name> --no-relay` / `set <name> --no-relay\|--allow-relay` stops that caller from hopping to other machines through this one (default for restricted tokens, `--allow-relay` opts out); `add <name> --code [--ttl 8h]` issues an authorization code: a temporary token (full access by default, [restricted](#restricted-project-tokens) with `--restricted`) valid 4h by default (1s through 90d), rejected with 101 once expired; when every code has expired and no permanent caller token exists (the default token does not count), `serve` stops itself (exit 0); `rotate <name> [--ttl 8h]` renews it |
| `peer add\|set\|list\|remove` | manage peers (`~/.agent-cli-x/peers.toml`); `list` shows the cached OS/arch and shell, refreshed by `peer add`, `info`, `upgrade` and `cp`; `set <name> --addr <ip:port>` / `--token <t>` changes a peer's address or token after checking it against the registered fingerprint; peers with no cached OS (registered by an older version) are looked up automatically (an unreachable one is retried at most once a day) |
| `hub serve\|invite\|join\|relay\|status\|leave` | self-hosted address discovery and optional encrypted relay, see [Hub](#self-hosted-hub) |
| `info <peer>` | OS, shell, the user `exec` runs as, installed dev tools (git, rg, python, node, cargo, go, docker ...), Windows POSIX tools and Git Bash, workspaces, deny rules; `info @all` is a one-line-per-peer overview. `--json` adds `reverse`: `{"access":true,"token":"<name>"}` when the peer has this machine registered with a token that still works, `{"access":false}` when it has not (`"registered":true`: its token was revoked or expired); absent when the peer is older than 0.0.28 or this machine has no `init` |
| `desktop windows <peer> [--title text] [--max N] [--offset N]` | visible Windows top-level windows, IDs, physical rectangles and per-window DPI |
| `desktop screenshot <peer> [--window foreground\|ID\|--screen\|--region X,Y,W,H] [--out local.png]` | native PNG capture, automatically downloaded to this machine; foreground window by default |
| `exec <peer> [--cwd] [--shell] [--timeout] [--env K=V] <cmd>` | run a command, streamed; `A,B` or `@all` runs on several peers in parallel |
| `exec <peer> --script <file>` | run the contents of a local script file (`-` = stdin) with the peer's shell: no nested quoting; CRLF and BOM are normalized |
| `exec <peer> --out <file> <cmd>` | write the command's stdout to a local file instead of the screen, complete (no head/tail cut); only a summary line (lines, bytes) is printed, stderr stays bounded. For diffs and generated text (`exec dev --out fix.patch "git diff"`); binary files belong to `get`. Overwrites the file; not with `--detach` or several peers |
| `exec <peer> --stdin <file> <cmd>` | feed a local file (`-` = this process's stdin) to the remote command's stdin, e.g. `exec db --stdin dump.sql "psql app"`; at most 8MB and the peer's `max_write_kb`; not with `--detach`. Without it the command's stdin is empty. In PowerShell read it with `[Console]::In.ReadToEnd()` (`$input` stays empty) |
| `upgrade <peer> [--binary <file> \| --latest] [--force]` | replace the peer's binary and restart its `serve` (`A,B` / `@all` allowed); `--latest` downloads the newest GitHub release for the peer's OS/arch (sha256-checked, cached in `~/.agent-cli-x/downloads/`) and skips peers already on it |
| `self-update [--check]` | replace this machine's binary with the latest GitHub release (`--check` only compares versions); a running local `serve` keeps the old version until restarted |
| `restart <peer> [--force]` | restart the peer's `serve` without replacing the binary (`A,B` / `@all` allowed) |
| `set-port <peer> <port>` | move the peer to another listen port without restarting it; also updates this machine's `peers.toml` |
| `exec <peer> --detach <cmd>`, `job list\|logs\|kill` | background jobs (`job logs --follow` exits with the job's code); they keep running across `restart` / `upgrade` of the peer |
| `ls` / `find` / `grep` / `read` / `write` / `edit` | file operations inside workspaces. `find <peer> '<glob>' [dir]` lists files by name, newest first (a pattern without `/` matches at any depth). `grep` takes `-C/-A/-B N` context, `-l` (files only) and `-c` (count per file). `edit --edits <file\|->` applies a JSON array `[{"old","new","all"?}]` in order, all or nothing. When `old` has no exact match, `edit` retries ignoring trailing whitespace and smart-quote / dash / special-space differences, replaces only the matched span and reports `fuzzy`. `read <peer> a b#100:200` reads several files in one call (per-file range after `#`); an image path (png/jpg/gif/webp/bmp) is downloaded to the local temp dir and its path printed. `write` creates missing parent dirs. Writes to the same file (`write`/`edit`/`rm`) are serialized on the peer |
| Output limits | Bounded head/tail logs, file windows and list/search pages; see [Output limits](#output-limits) for budgets and continuation flags |
| `rm <peer> <path> [-r] [--permanent]` | delete a file or directory: moved to the peer's recycle bin by default (undo with `rollback`); `--permanent` deletes for good |
| `purge <peer> <op_id>` | permanently remove what an operation left behind (its recycle-bin entries and backups) to free space; it can no longer be rolled back |
| `put <peer> <local> <dest>` / `get <peer> <src> <local>` | transfer files or directories (`--exclude`) |
| `sync <peer> <local-dir> <dest> [--pull] [--delete] [--dry-run] [--force]` | keep a local directory and a peer directory in step: sends a manifest (path, size, sha256) and only new or changed files move. Pushes by default; `--pull` brings the peer's changes into the local directory. Honors `.gitignore` (`--no-ignore` to include ignored files) and `--exclude`, skips `.git` and symlinks. Each sync is remembered (`~/.agent-cli-x/sync/`), so the next one is a three-way comparison: a file changed only on the receiving side is left alone and reported, a file changed on both sides is a conflict (exit 105, nothing is changed). `--delete` removes files the sending side no longer has, except files ignored by either side's `.gitignore` and files created on the receiving side since the last sync. `--force` ignores the record and makes the receiving side match the sending side. Pushed changes form one operation (`rollback <op_id>`); local files a pull replaces or deletes are copied to `~/.agent-cli-x/sync-backup/` (kept 7 days). Files the peer's path rules don't allow are skipped and listed |
| `cp <src-peer> <src> <dst-peer> <dest>` | copy between two peers: streamed through this machine without touching its disk (`--exclude`; undo on the destination with `rollback`). The destination needs 0.0.4+; with an older one it falls back to a temporary local copy that is deleted afterwards |
| `rollback <peer> <op_id>` | undo a write/edit/put/rm; peer `@local` undoes a change a caller made on this machine (op IDs are in `~/.agent-cli-x/audit/`) |
| `fetch <peer> <URL> --out <file> [--sha256 HEX]` | Download one HTTP(S) file, automatically retry and verify it. See [File downloads](#file-downloads) |
| `proxy <peer> -- <command>` | run a **local** command with its HTTP(S) downloads going out through the peer; see [Network proxy](#network-proxy) |
| `forward <peer> <port\|local:remote>... [-- <command>]` | reach TCP ports on the peer's loopback from `127.0.0.1` here (dev servers, debuggers, databases); see [Port forwarding](#port-forwarding) |
| `skill` | print the agent guide |

Paths use `workspace:relative/path`. Use `agent-cli-x -h` for the grouped index, `agent-cli-x --help` for guidance on choosing commands, and `agent-cli-x help exec` for individual options. `job list B --max 10` accepts the original `--limit` spelling. For `ls` and `grep`, pass `next_offset` to `--offset` to skip rows. For `job logs`, use the byte `offset` returned by the last read.

After verifying the fingerprint, `peer add` shares the caller’s hostname with the peer. On successful authentication the peer logs the source IP and hostname for display. The hostname plays no role in authentication. Routine `info` checks do not send it.

`peer list [query...]` narrows the list by case-insensitive substring of name, node name, IP:port, OS or remark; several terms must all match (`peer list linux 10.0.0`, `peer list prod`). No match exits 1.

Peer remarks are local to the caller and appear in `peer list` and `info` (including JSON). Use `peer add <name> <addr> --token <token> --fingerprint <fingerprint> --remark "production"` when registering, or `peer set <name> --remark "production"` to edit offline; `--remark ""` clears it. Remarks accept one line, at most 300 characters (1200 UTF-8 bytes), without control characters. Re-registering without `--remark` preserves the existing remark.

### Output limits

The same data budgets apply to ordinary output and JSON. JSON escaping, metadata and `read -n` line numbers add presentation overhead.

| Command | Default budget | Retrieve omitted data |
|---|---|---|
| `exec`, `job logs` | stdout/stderr share first + last 100 lines / 16KB each; 2000 characters per line | Full local `log` retained after any cut; `--full` removes normal trimming |
| Multi-peer `exec` | Each peer shares first + last 50 lines / 8KB each | Each peer has its own full local log |
| `read` without an end line | 2000 lines / 64KB; 2000 characters per line. Several paths share this one window; files that no longer fit are listed as `skipped` | `--lines N:` (or `path#N:` with several paths) / JSON `next_start` continues; clipped lines give a `get` command for full text |
| `ls` | 500 entries; up to 60KB of serialized entries, reserving space for metadata within 64KB | `--offset N` / JSON `next_offset`; `--max` changes the entry count |
| `find` | 200 paths, newest first; scan stops after 100000 matches (`total_capped`) | Narrow the pattern/dir or raise `--max` |
| `grep` | 200 matches (files with `-l`/`-c`) / 300 characters per line; up to 60KB of serialized entries including `-C/-A/-B` context lines | Same pagination as `ls`; narrow with `--glob` |
| `sync` | Lists 30 changed paths (`+` written, `-` deleted) and 30 conflicts after the totals; files left alone and skipped files: 10 names each, plus counts | `--dry-run --json` before syncing shows the same plan; totals are always complete |
| `desktop windows` | 50 windows / 32KB of entries; titles clipped to 200 characters | `--offset` / `next_offset`, `--max`; `--full` preserves titles and raises the page byte cap to 8MB, while `--max` still applies |
| `desktop screenshot` | PNG preview: longest edge <=1600 pixels and <=1MB; shrinks further if needed | `--max-edge N`, a smaller `--region`, or `--full` for original pixels (hard cap 64M pixels / 32MB PNG) |

- Use `agent-cli-x exec B --smart "cargo test"` or `agent-cli-x job logs B ID --smart --follow` for noisy logs. The view is produced at the end of the call. It shares the usual combined line and byte budget, folds consecutive identical complete lines on the same stream (`[L12 ×8]` means eight occurrences starting at line 12 of this read), and favors errors, nearby lines, stack frames and warnings even on exit 0. Long lines can show the beginning, a diagnostic excerpt and the end. Selection is heuristic. Use regular output for data or patches. `--smart` conflicts with `--full`, `--out` and `--detach`.
- Folded copies count as omitted. The local `log` contains the unabridged decoded text received in this call. Check `log_error` if saving failed (`log` is null) and `remote_log_error` for an incomplete job log on the peer. Check disk space before retrying a log read. Avoid re-running a command with side effects.
- `agent-cli-x job logs B ID --json` returns `status`, `exit_code` and the next UTF-8 byte `offset`. Pass it unchanged to `agent-cli-x job logs B ID --offset N --follow`. This reads only new bytes, including after a folded view. The cursor advances over omitted text. Reuse the earlier offset to recover that range. Invalid byte boundaries or offsets past EOF return 110 on updated peers.
- For job logs, success requires `status=exited` and `exit_code=0`. A poll of a running job returns CLI 0 with JSON `exit_code=null`. A lost job returns CLI 1 with a null code. A killed job returns 137. A timeout returns CLI 104 with `status=timed_out`. An interrupted read with complete frames reports `status=unknown`, a resume offset and an error.
- In JSON, read `log` for the recovery path and `log_error` for save failures. The inline omission marker in a regular log view no longer repeats the path.
- JSON reports `truncated`, omitted line/byte/character counts, and a log path or continuation cursor. List/search pages stop after detecting another result, so the remaining count is a lower bound. Ordinary output gives the equivalent retrieval command on stderr. Page order is stable while the tree and file contents remain unchanged.
- `ls` / `grep --full` removes byte and row clipping; `--max` still applies. Old peers without pagination reject a requested nonzero offset with an upgrade hint rather than silently repeating the first page.
- An explicit `read --lines START:END` permits long lines but remains capped by `max_read_kb`; a single line exceeding that cap returns an error with a download command.
- Explicit large-output representations remain memory-bounded: single-peer `--full --json` keeps at most 1MB total, and multi-peer `--full` keeps 8MB per peer. Check the local log for the remainder and verify there is no `log_error`. Single-peer ordinary `--full` streams all output.

### Native Windows desktop observation

Available from 0.0.11. The caller can run on any supported OS; the peer must run Windows 10 (1703+) or Windows 11 in an unlocked, connected user session. The feature is off by default. The peer owner enables all authenticated callers' read-only desktop observation with `[policy] desktop_capture = true`, then restarts `serve`. This gates the desktop API separately from workspace paths and command rules; arbitrary `exec` commands still run with the serve user's rights. A Windows service in session 0 cannot capture the interactive user's desktop.

```bash
agent-cli-x desktop windows win --title Codex --max 10
agent-cli-x desktop screenshot win --out ./foreground.png
agent-cli-x desktop screenshot win --window 0x123ABC --out ./window.png --json
agent-cli-x desktop screenshot win --region -1920,0,800,600 --out ./region.png
```

PNG bytes travel directly over the pinned TLS connection; no capture scripts, remote image files, or Base64 stdout are used. `--out` is a **local file**, is returned as an absolute `path`, and never overwrites an existing file (105). Without `--out`, a unique PNG is saved under the caller's `~/.agent-cli-x/screenshots/`. Failed downloads remove their partial local file. Successful screenshots remain until the caller removes them.

Coordinates are physical virtual-desktop pixels, including negative monitor origins. JSON includes `rect`, image `width`/`height`, `scale_x`/`scale_y` (source pixels per image pixel), and UTC `captured_at`. For example, desktop X = `rect.x + image_x * scale_x`. Window captures also report `dpi`; screen/region captures report `null` because they may span monitors with different DPI settings.

Capture reads **displayed pixels**, including layered/overlapping windows. Selecting a window crops its visible desktop bounds; it does not activate it or recover covered content. Background targets and partly off-screen windows receive a warning. Hidden, minimized or wholly off-screen targets are rejected. Window enumeration order can change with the desktop's Z-order; rerun the title filter when a window disappears. No keyboard, mouse, activation, or accessibility controls are included in this phase.

`info` exposes native support and the permission state. Errors use 102 for disabled desktop permission, 103 for a vanished window, 105 for an unusable window/local file conflict, 112 for a locked/disconnected/non-interactive desktop, and 113 for an unsupported peer OS. Images are not stored on the peer; the audit log records metadata, not image bytes or window titles.

Interactive validation on Windows: `cargo test --test e2e native_desktop_roundtrip -- --ignored --test-threads=1`. This uses isolated client/server profiles and only reads pixels; it does not activate windows or upgrade an existing service.

### Network proxy

For installs and downloads, first use a trusted regional mirror or registry directly from the machine doing the download. Use the upstream source when no suitable mirror is available. If direct downloads remain slow, run the command here and send its traffic through a peer with a faster route.

```bash
agent-cli-x proxy dev -- pnpm install
agent-cli-x proxy dev -- git clone https://github.com/owner/repo
agent-cli-x proxy dev -- curl -fLO https://example.com/big.zip
```

**Enable it on the peer** (off by default): set `net_proxy = true` under `[policy]` in its `config.toml`, run `agent-cli-x serve --check`, then restart `serve`. `info` then shows `network proxy: enabled`.

How it works: while the command runs, this machine listens on a random `127.0.0.1` port with a random password and sets `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, the npm proxy variables and `NODE_USE_ENV_PROXY=1` for the command only. Each connection travels over the usual pinned TLS to the peer, which connects to the target with its own network settings (VPN or TUN included) and resolves the name itself. The peer needs no extra port or firewall rule and stores nothing. The command's exit code is passed through, and one summary line on stderr reports connections and bytes.

- Only programs that honor the proxy variables use it: npm, pnpm, pip, uv, cargo, git over HTTPS, curl, Go, PowerShell 7 web cmdlets. SSH, Java build tools and some download scripts don't; the summary says `no connections` when the proxy was bypassed. A proxy set in a program's own config (git `http.proxy`, pip `proxy`) may take precedence.
- `NO_PROXY` entries you already have stay direct, and `localhost` is always direct.
- The peer refuses loopback, link-local and its own addresses unless `net_proxy_local = true`. Other LAN addresses the peer can reach **are** reachable.
- Tokens issued with `--no-relay` are refused. Every target `host:port` is written to the peer's audit log.
- Limits: 48 simultaneous connections (further ones wait), idle connections close after 5 minutes. Revoking a token doesn't cut connections already open.

### File downloads

```bash
agent-cli-x fetch dev https://example.com/big.zip --out ./big.zip
agent-cli-x fetch dev "$URL" --out ./tool.zip --sha256 "$SHA256" --json
```

- `--via auto` uses the existing proxy tunnel. If the connection fails before a valid HTTP response, it tries the peer download endpoint. `--via proxy` keeps HTTPS termination on the caller. `--via peer` sends the full URL, including any query string, to the peer. The peer downloads into an automatically deleted file and sends back the data and SHA-256 over the authenticated connection. This route needs a peer with `fetch` support and respects `max_transfer_mb`. Both routes require `net_proxy` and apply `net_proxy_local` and `--no-relay` on every hop. No external downloader is needed.
- Supply the publisher's 64-digit hexadecimal `--sha256` to verify the artifact against a known digest. The built-in check compares the received bytes to the saved file. Existing output and digest mismatches return 105. The file is published only after verification, using a hard link in the destination directory or a move where links are unsupported (exFAT, FAT32, some network shares). If publishing fails, the error gives the path of the verified download.
- Transient failures get two retries by default (`--retries 0` to `8`). Re-run the same command to resume. A partial file stays beside the output in a hidden `.acx-fetch-*` directory when a strong ETag or expected hash is available. If the origin ignores the range, the download starts over. An invalid range gets one clean restart. Each body has a 30-minute limit and read stalls time out after 30 seconds. Slow downloads print one progress line to stderr every 30 seconds. With the peer route it reads `waiting for data` until the peer has finished its own download.
- Success prints one line. JSON includes `via`, `attempts`, `resumed_bytes`, `bytes`, `sha256` and `out`. Use `--via proxy` with private HTTPS URLs if the peer should only see the destination host and port.

### Port forwarding

Open a dev server, debugger or database running on a peer from this machine:

```bash
agent-cli-x forward dev 5173 -- curl -s http://127.0.0.1:5173/    # only while the command runs
agent-cli-x forward dev 15432:5432 9229                            # until stopped (Ctrl+C)
```

`PORT` listens on the same port here; `LOCAL:REMOTE` picks another local port. Several mappings can be given at once. This machine listens on `127.0.0.1` (and `::1` when available) only. Each connection is a separate tunnel over the pinned TLS connection to the peer, which connects to `127.0.0.1` / `::1` on its side. With `-- <command>` the forwarding lasts while the command runs, its exit code is passed through and one summary line goes to stderr; without a command it runs until stopped.

- On by default because `exec` can reach the same ports anyway; the peer owner can refuse it with `[policy] port_forward = false` (102). Only loopback targets are allowed; other hosts belong to [Network proxy](#network-proxy).
- A peer port with nothing listening is reported once as a warning and the command still runs (the service may start later). A local port already in use is refused (105) with a suggested alternative.
- Idle connections close after 1 hour; 48 tunnels per peer at once (shared with `proxy`). Every connection is written to the peer's audit log.

### Remote development on Windows

AI agents mostly write POSIX commands. On a Windows peer, `exec` defaults to PowerShell, so `info` and `peer list` say what else works:

- **POSIX tools.** `serve` detects WinuxCmd, uutils coreutils, busybox, Git for Windows (`usr\bin`) or MSYS2, in that order, and appends that directory to the end of `exec`'s PATH (`posix_tools = "path"`, the default). `grep`, `sed`, `head`, `tail`, `wc`, `xargs` and friends then work in `pwsh`; Windows programs (`find.exe`, `sort.exe`) and PowerShell aliases (`ls`, `cat`, `rm`, `cp`, `mv`, `sort`) keep priority. The shell shows as `pwsh+tools`.
- With `posix_tools = "full"` the aliases `ls cat cp mv rm sort tee diff find timeout` (and `curl`/`wget` where provided) point to the POSIX programs as well, so `ls -la`, `rm -rf build`, `find . -name '*.rs'` behave as on Linux, while the cmdlets stay available by name (`Get-ChildItem`, `Remove-Item` ...). The shell shows as `pwsh+posix`. Exit codes and pipes between programs work normally.
- A multi-call program without per-command links (`coreutils.exe`, `busybox.exe`, or `posix_dir` pointing at one) gets hard links for each of its commands under `~/.agent-cli-x/posix/` once. `posix_dir` overrides detection; `posix_tools = "off"` leaves PATH alone. Restart `serve` after installing tools.
- **bash.** `--shell bash` / `--shell sh` use Git Bash (or MSYS2), never `System32\bash.exe`, which is WSL's launcher and would run the command in Linux. Without Git for Windows these shells fail with 113.
- **Fresh PATH.** With `login_env = true` (default) every `exec` appends PATH entries that were added to the registry after `serve` started, so tools installed by an earlier `exec` (winget, scoop, installers) are found without a restart.

On Linux, `login_env = true` makes `serve` run the user's login shell once in the background at startup (`$SHELL -l -i`, 10 s limit) and gives `exec` its environment: PATH from `~/.profile` / `~/.bashrc` (nvm, rustup, Go, pyenv), so a `serve` started by systemd finds the same tools as an SSH session. Variables that `serve` sets itself and `--env` still win. If the shell fails, `info` reports it and `exec` keeps the service environment.

### Delegating work to an agent on a peer

A peer with an AI coding CLI (`info` lists `codex`, `claude`, `gemini`) can take a self-contained task while this machine's agent keeps only the brief, the answer and the diff in its context. The other agent's tokens are billed to its own account.

```bash
agent-cli-x sync dev . home:code/app --delete              # push the current tree
agent-cli-x exec dev --detach --cwd home:code/app --script task.sh
#   task.sh: codex exec -s workspace-write -o .agent-answer.md "<task>" > .agent.log 2>&1
agent-cli-x job logs dev <id> --follow                     # wait; prints only head/tail
agent-cli-x read dev home:code/app/.agent-answer.md        # the agent's short answer
agent-cli-x exec dev --cwd home:code/app --out task.patch "git diff"   # review the change locally
agent-cli-x sync dev . home:code/app --pull                # bring it back
```

- Write the brief so it stands alone: the remote agent doesn't see this conversation. Ask for a short final answer in a file instead of reading its log.
- Sandboxed agents often have no network: build or fetch dependencies on the peer first.
- Pull before pushing again. If both sides changed a file, `sync` stops with 105 instead of overwriting either version.

## Multiple machines

Every machine runs `serve` and registers the others as peers, so A, B and C can all call each other. A full mesh of N machines needs N×(N−1) `peer add` commands. `token add <caller>` prints each one for you.

- **One command, many peers.** `exec A,B,C <cmd>` or `exec @all <cmd>` runs in parallel and prints the output grouped by peer, followed by a summary line. The exit code is 0 when every peer succeeded, otherwise the first failing peer's code. `--json` returns one result per peer. `info @all` shows which peers are online, their versions and latency.
- **Per-caller tokens.** `token add <name>` issues a token for one caller. `token remove <name>` revokes it without affecting the others, and `token rotate <name>` replaces it. Only the sha256 of these tokens is stored, in `~/.agent-cli-x/tokens.toml`. Changes take effect immediately, with no `serve` restart. The audit log records which token made each request (`"caller"`). The original `token` in `config.toml` remains valid under the name `default`.
- **Version check.** Every response carries the server version. When a peer runs a different version, the client prints a one-time hint to run `agent-cli-x upgrade <peer>`.
- **New-version reminder.** At most once a day, a detached background process asks GitHub for the latest stable release (the `releases/latest` redirect, no API rate limit) and caches it in `~/.agent-cli-x/update-check.json`. The next command prints one stderr line per new version. Commands never wait for the network. Set `AGENT_CLI_X_NO_UPDATE_CHECK=1` to turn it off; it is also skipped inside `--no-relay` execs and for `serve`. Downloads honor `HTTPS_PROXY` (`http://host:port`), so `agent-cli-x proxy <peer> -- agent-cli-x upgrade <peer> --latest` goes out through a peer's network. A release download gives up after 30 s without data or 5 minutes in total (exit 104, with how far it got); slow downloads print progress every minute. Prebuilt releases exist for Linux x86_64 / aarch64, macOS x86_64 / aarch64 and Windows x86_64; other platforms use `--binary`.
- **Remote upgrade.** `upgrade <peer>` uploads the local binary, or `--binary <file>` for a peer with a different OS or architecture. The peer checks the sha256, runs the new file's `--version`, swaps it into place, and restarts. The client waits until the new process answers. Background jobs keep running (see below). Peers on 0.0.2 or earlier have no upgrade endpoint and must be upgraded by hand once.
  - Under **systemd**, `serve` exits with code 75 and the unit's `Restart=on-failure` brings it back.
  - Everywhere else (Task Scheduler, a terminal, `nohup`), it starts the new `serve` detached and exits.
  - Set `AGENT_CLI_X_RESTART=exit` to force the exit-and-restart behaviour for another supervisor.
  - The client waits up to 60 seconds for the new process (150 seconds for a Windows peer, because Task Scheduler restarts a task no sooner than one minute after it exits), then checks once more. If the peer still isn't back it exits with 104: the restart was issued but not confirmed yet, so check later with `info`.
- **Restart.** `restart <peer>` restarts `serve` the same way without uploading anything.
- **Background jobs survive restarts.** Each `exec --detach` job runs under its own small supervisor process (`agent-cli-x job-run`, started detached from `serve`). The supervisor runs the command, writes its output and result into `~/.agent-cli-x/jobs/<id>/` and enforces the timeout. `serve` only reads those files, so a restarted or upgraded `serve` keeps showing, following and killing jobs started before. A job shows as `lost` only if its supervisor is gone (the machine rebooted, or someone killed it). The one exception is systemd with the default `KillMode=control-group`: when `serve` exits for a restart, systemd kills every process in the unit, jobs included. Add `KillMode=process` to the unit as shown in [Start at boot](#start-at-boot-recommended). Until you do, `upgrade` / `restart` refuse while jobs are running unless you pass `--force`, and `doctor` warns about it.
- **Config check before restarting.** Before `upgrade` or `restart`, the peer validates its own `config.toml`, workspaces and certificate exactly as a fresh `serve` would. If anything is wrong it refuses with exit 109 and says why, instead of restarting into a process that can't start.
- **Broken config at startup.** Every time `serve` starts successfully it saves a copy as `~/.agent-cli-x/config.toml.last-good`. If `config.toml` later fails to parse or validate, `serve` logs the error and runs on that copy instead of exiting, so the machine stays reachable. `info` then shows a `配置异常` line (`config_error` in `--json`), `info @all` marks the peer, and `doctor` on the machine reports the config as failed. Fix the file and run `restart <peer>`. Note that the old copy may carry looser rules than the ones you were trying to set. A missing `config.toml` does not fall back.
- **Change the listen port.** `set-port <peer> <port>` asks the peer to listen on the new port as well, confirms through the new port that this machine can reach it, and only then writes `listen` into the peer's `config.toml` and closes the old port. No restart is needed. If the new port can't be reached (a firewall or cloud security group), the change is rolled back and the old port keeps working. Other machines that registered the peer must run `peer set <name> --addr <ip:new-port>`, and the command prints that line for you. Firewall: when the peer's `serve` runs as admin/root it opens the new port itself (Windows: the per-program rule covers every port; Linux: allows the new port in ufw/firewalld) and, once switched, removes the rule it had added for the old port (on Windows, an old per-port `agent-cli-x` rule once the per-program rule exists; on Linux, only ports agent-cli-x opened itself). A rolled-back or expired switch removes the rule for the new port again. Without those rights the error tells you to run `agent-cli-x firewall open` on the peer.
- **Handshake failures.** When TCP connects but TLS fails, the error says why. A dropped connection usually means something other than `serve` is on that port, for example a port forwarder whose backend `serve` has exited. Check the peer's `~/.agent-cli-x/serve-logs/`.
- A [hub](#self-hosted-hub) can relay a paired connection. It grants no access to other peers or to the host running the hub.

### Self-hosted hub

Run a hub on a server both machines can reach. Discovery and relay share one TCP port (47822 by default). The hub needs neither a regular `serve` process nor any peer tokens.

```bash
# In separate terminals on the server, substitute a reachable IP or DNS name
agent-cli-x hub serve
agent-cli-x hub invite --host hub.example.org
```

Alternatively, build and run the [Compose service](../deploy/hub/compose.yaml) from source.

```bash
cd deploy/hub
docker compose up -d --build
docker compose exec hub agent-cli-x hub invite --host hub.example.org
```

Keep the named `hub-data` volume across upgrades for the certificate, join key and address records. To use a different external port, e.g. 16003, set `export HUB_PORT=16003` before starting Compose and add `--port 16003` to the invite command. Any reverse proxy must pass raw TCP through unchanged.

#### Cloudflare Pages Hub

The [Cloudflare deployment](../deploy/hub/cloudflare) runs on Workers Free with a SQLite-backed Durable Object. Pages provides a `pages.dev` HTTPS hostname for the WebSocket endpoint. The hosted Hub uses the hostname's HTTPS certificate, and paired peers verify each other's pinned certificate over the relay.

With Wrangler authenticated to the target account, run from the repository root. Keep the join key file across deployments and share it only with the machines joining the Hub.

```bash
umask 077
mkdir -p "$HOME/.config/agent-cli-x-cloudflare"
key="$HOME/.config/agent-cli-x-cloudflare/hub-join-key"
test -s "$key" || openssl rand -hex 24 > "$key"
(cd deploy/hub/cloudflare && npx wrangler deploy && npx wrangler secret put HUB_JOIN_KEY < "$key")
(cd deploy/hub/cloudflare/pages && npx wrangler pages project create agent-cli-x-hub --production-branch main --force)
(cd deploy/hub/cloudflare/pages && npx wrangler pages deploy public --branch main)
```

Create the Pages project once. On each machine, use the hostname printed by the Pages deployment and the join key from the Hub operator. Add `--relay` on machines that accept inbound relay calls.

```bash
agent-cli-x hub join wss://hub-example.pages.dev --key - < /path/to/hub-join-key
```

**Connect A to B**

1. Run the printed `agent-cli-x hub join …` on A and B. Share the join key only with trusted machines.
2. On B, run a relay-capable `serve` and enable inbound relay with `agent-cli-x hub relay on` or add `--relay` when joining. Check for `inbound relay online` in `agent-cli-x hub status` after a few seconds. On Windows use the Hub page.
3. If paired already, run `agent-cli-x info B` on A. Relayed calls show `via hub` (`via_hub: true` in JSON). For first pairing without direct access, run `agent-cli-x token add A` on B. Replace the address in the printed pairing command with `hub://`, remove `--fallback` and its value if present, keep B’s token and fingerprint and run it on A. On desktop select “Connect only through the hub” when adding the machine.

```bash
# On A, supply B's token on stdin
agent-cli-x peer add B hub:// --fingerprint <B-fingerprint> --token -
agent-cli-x exec B "echo ok"
# Change an existing pairing to relay only, or back to direct first
agent-cli-x peer set B --addr hub://
agent-cli-x peer set B --addr 10.0.0.3:47821
```

- **Relay.** B opens an outbound control connection using its own certificate. A pins B’s certificate again inside the tunnel before sending the peer token. The hub can observe timing and volume. Commands, files and forwarded traffic stay encrypted end to end and B enforces the same token and policies. Audit records show `hub:IP` for the relay source. Even a loopback-only service accepts remote connections when explicitly enabled.
- **Stopping.** `hub relay off` stops new inbound relay connections. `hub leave` leaves the hub. Existing sessions can finish. In `hub status --json`, `relay_enabled` is the local switch, `relay_online` indicates a live control connection and `registered` indicates an address record.
- **Limits.** Up to 32 relay listeners share the hub’s 64 connection handlers with requests and active tunnels. Tunnels idle in both directions for about 30 minutes are closed.
- **Reporting.** On a joined machine, `serve` reports its LAN addresses at startup, within 10 seconds of a change (IP, or port after `set-port`) and every 10 minutes. `join` and `leave` need no `serve` restart. VPN/proxy/container adapters are excluded from the extra reported addresses; use `hub join ... --advertise <host[:port]>` to report a fixed address instead (port mapping, NAT). A `serve` listening only on loopback reports nothing.
- **Looking up.** Only when connecting to a registered peer fails (100), or a different machine answers at its address (106). The caller asks the hub, connects to the reported addresses with the **registered** fingerprint, and on a match saves the address and prints `[agent-cli-x: B moved <old> -> <new>; peers.toml updated]` on stderr. When the relay is online and a short search for a direct address fails, the caller falls back to relay without changing the stored address. Route selection ends before sending a request. `hub://` always uses the relay. `set-port` requires direct verification. If it doesn't help, the original error and exit code stay, with a note such as `hub: same address, machine last reported 3h ago` (the machine is probably off). Direct `peer add` tries only the supplied addresses, including any listed in `--fallback`. `peer set --addr` and `set-port` use the specified address.
- **Windows.** `agent-cli-x autostart enable --hub --firewall` runs the hub now and at every boot as a scheduled task (`agent-cli-x-hub`), with one UAC prompt; `autostart disable --hub` stops and removes it.
- **More machines.** Any joined machine can print the join command with `hub invite`.
- **Callers only.** A machine that only calls others doesn't need `init`: `hub join` is enough.
- **Security.** The hub knows fingerprints, machine names and addresses, never peer tokens. The reporting machine proves possession of its certificate key, so holding the join key is not enough to register an address for someone else. A compromised hub can reveal the address list or return wrong addresses (the call then fails), but can't impersonate a peer. The join key is in `~/.agent-cli-x/hub.toml` on each machine and `~/.agent-cli-x/hub/join-key` on a native Hub host. To replace it on a native Hub, delete `join-key`, restart the hub and join again everywhere. On Cloudflare update `HUB_JOIN_KEY` and join again everywhere.
- **If the hub is down**, peers whose address hasn't changed work as before. Relay sessions drop and listeners reconnect automatically. Address records survive a restart (`~/.agent-cli-x/hub/nodes.json`).
- **Versions.** Address discovery requires 0.0.26 or newer. Relay requires support on all three machines. Existing configurations keep inbound relay off.

The hub needs no access to the machine it runs on, so on Linux run it as a throwaway system user:

```ini
# /etc/systemd/system/agent-cli-x-hub.service
[Unit]
Description=agent-cli-x hub
After=network-online.target
Wants=network-online.target

[Service]
ExecStart=/usr/local/bin/agent-cli-x hub serve
Environment=AGENT_CLI_X_HOME=/var/lib/agent-cli-x-hub
DynamicUser=yes
StateDirectory=agent-cli-x-hub
StateDirectoryMode=0700
ProtectHome=yes
Restart=always
RestartSec=5

[Install]
WantedBy=multi-user.target
```

With this unit print the join command with `sudo AGENT_CLI_X_HOME=/var/lib/agent-cli-x-hub agent-cli-x hub invite`. Allow the port from your network only, e.g. `sudo ufw allow from 10.0.0.0/8 to any port 47822 proto tcp`.

### Temporary permissions

New named tokens expire after at most 90 days. Plain `token add NAME` defaults to 90 days. Use `--code` for a 4-hour default or add `--ttl 30m`, `--ttl 8h` or `--ttl 90d`. Bare integers mean hours. Existing permanent tokens keep their lifetime. The owner credential in config.toml stays separate. A server with only expiring caller tokens stops when the last one expires.

Run the following commands with the peer owner's CLI and state directory. The normal administrative session or dedicated SSH can do this. Never give administrative credentials to a project shell.

```sh
agent-cli-x policy status builder --json
agent-cli-x policy lock builder network --reason "offline builds"
agent-cli-x policy grant builder network --ttl 20m --reason "dependency refresh"
agent-cli-x policy revoke builder network --reason "download complete"
agent-cli-x policy history builder --json
```

- The scopes are `exec`, `write`, `upload`, `download` and `network`. `lock` disables the scope and clears its grant. Without a Linux sandbox, a shell can write whatever the service user can, so `write` stays locked only while `exec` is locked too. Lock `exec` first. To reopen both, grant `write` first and for longer than `exec`. `grant` (alias `unlock`) temporarily enables that scope. `revoke` cancels the grant and restores the baseline, including any lock. A temporary grant must fit within the token lifetime. `policy renew NAME --ttl 30d --reason TICKET` changes a valid restricted token's expiry and preserves the pairing. Rotate expired credentials. Explicitly reassigning a preset resets scoped overrides.
- `status` (alias `explain`) reports the token policy before site and OS limits. The history command reads up to 50 records from the last 90 UTC days of local audit files. The default audit retention is 30 days. Reasons are recorded. Keep secrets out of them.
- Use `require_sandbox = true` in `[policy]` to reject restricted tokens without an explicit Linux sandbox. Migrate existing tokens with `token set NAME --sandbox --workspace PROJECT --no-relay` (tokens that are already restricted keep their relay setting). Upgrade the server and issuer first. Preserve a separate administrative path. A sandbox network grant cannot override a workspace with `network = "none"`. A write lock also mounts the sandbox workspace read-only. Ordinary service-user execution cannot enforce filesystem isolation. Transfer settings only control the transfer APIs.
- For nested rootless containers, `nested_container = true` under `[policy.sandboxes.PROJECT]` opts into a separate bubblewrap layout. It needs a trusted, isolated outer container. It uses an empty /proc, individual device bindings, the outer hostname and a private temporary root. It omits the host sandbox's nested user namespace prohibition. It exposes read-only toolchains under /opt/rustup/toolchains, /opt/cargo/bin and /opt/uv/bin when installed. For inherited networking provision the image's /usr/share/agent-cli-x/resolv.conf. Keep credentials out of /usr, the toolchains and the entire project tree, including Git history. Tools depending on /proc may fail.
- The server checks each request. Named commands, detached jobs and transfers recheck authorization during progress. They stop when a permission they started with is withdrawn or expires, when the token is rotated or removed, or when its workspace, sandbox or project environment access changes. Additional permissions and renewals do not interrupt them. If `tokens.toml` cannot be parsed, the last valid permissions apply until they expire. Blocking I/O can delay cancellation. Work that already completed or was handed off externally cannot be rolled back by revoking a grant.

#### Owner-defined actions

On a Linux peer requiring sandboxed tokens the owner can create `actions/health.toml` in the private server state. Give the operation a dedicated non-root UID and GID distinct from sandbox identities. Install trusted programs outside all workspaces. Never use a shell that imports project code, an unrestricted SSH key or Docker socket access. A dedicated wrapper can call a narrowly authorized downstream operation. Review the executable and its dependencies whenever deploying changes.

```toml
uid = 2002
gid = 2002
program = "/usr/bin/echo"
args = ["healthy"]
```

```sh
# Owner, on the peer
agent-cli-x policy approve builder health --ttl 5m --reason "deployment check"
# Caller, using the peer alias
agent-cli-x policy run my-peer health
# Owner
agent-cli-x policy withdraw builder health --reason "check finished"
```

The action runs with fixed arguments, no stdin, a clean environment, a 60-second limit and 64 KiB of stdout. Editing the definition invalidates its grant. An action also needs execution and network permission. The caller cannot change the definition through the API.

### Restricted project tokens

Use this opt-in mode to prevent accidental host inspection by a trusted agent. Run these commands on the controlled machine using an updated CLI and server.

```bash
agent-cli-x token add build --restricted --workspace proj
agent-cli-x token add guest --restricted --code --ttl 4h
agent-cli-x token set build --restricted --workspace proj
agent-cli-x token set build --unrestricted
```

The owner chooses a restricted default per workspace. Only `token add/set --restricted` uses that default. Plain `token add NAME` still grants full access. Restricted callers cannot change presets.

| Preset | Execution | Direct project `.env` reads |
| --- | --- | --- |
| `strict` | Default for restricted tokens without a site default. Runs as the service user. | Denied |
| `developer` | Trusted AI development in an explicit project workspace. Runs as the service user. | Enabled by default on Unix, subject to owner rules. Can be disabled. |
| `sandbox` | Linux namespaces and a separate UID. Requires a workspace sandbox policy. | Denied. No fallback on launch failure. |

`--preset strict|developer|sandbox` selects a built-in preset independently of the workspace default. `--profile NAME` takes its workspace and permissions from the site profile. Windows invitations offer Default, Strict, Developer and Custom. Direct project `.env` reads remain disabled on Windows. Choose the workspace by name. Omitting it selects the current default, which can be the automatic `home` workspace exposing the user's home directory. Prefer an explicit project workspace. With several workspaces and no default, specify `--workspace`. The default token cannot be restricted.

Restricted tokens also get [`--no-relay`](#one-way-access) unless you pass `--allow-relay`, which lets the caller use this machine's saved peer tokens with their full access. Restricting an existing unrestricted token sets it too. Tokens that are already restricted keep their relay setting until you change it with `token set NAME --no-relay`. `--unrestricted` leaves the setting unchanged.

- Review the local workspace path and bulk transfer permissions before sharing the pairing command. Restricted invitations use a random alias. The connection address and certificate fingerprint are still required. Share only the pairing command, never the full issuance JSON.
- `peer list` caches `restricted(workspace)`. Use `info B` after changing access. Refreshing a restricted entry removes its cached node name, ID and POSIX tool mode. User-chosen aliases and remarks stay intact.
- Searching for literals such as `git grep 'new Date('` is allowed. Common host queries such as JavaScript `Date()` and Python `time.asctime()` are denied. A quoted downstream payload, including an `Invoke-Command` script block, is separate from local substitutions and subsequent commands.
- Save the operation ID for the owner if recovery is needed. Restricted writes with a backup report `can_rollback: false` in JSON.
- `info` shows the mode, platform, shell and effective workspace and transfer permissions. It omits host identity, start time, account, real paths and tool inventory.
- File APIs and the initial execution directory are limited to one workspace. Existing path rules still apply. Sensitive paths such as `.ssh`, `.env.prod`, `localtime` and `timezone` are excluded. Upload and sync push are enabled by default. Download, copying from this peer and sync pull are disabled. Reading and editing files are independent of transfer permissions.
- Outside the Linux sandbox, commands run as the service user. The peer checks command text, `--script`, common interpreter input via `--stdin` and detached jobs for common clock, time zone, identity, environment, network and proxy queries. For example, `date`, `Get-TimeZone` and `cat /etc/localtime` are refused. `ssh target date` queries the downstream machine and remains allowed. Separate local commands are still checked. A policy refusal returns 102. Stop the denied operation.
- Restricted commands also check direct local home and credential access, including `ls /root`, `cd ~`, `cat .sshctl/servers.json`, inventory backups, credential exports and local redirections. File APIs protect the same credential paths, including common local environment files. Keep templates such as `.env.example` in the project. Use installed Git and sshctl commands for authentication. For example, `sshctl --secure exec target -- 'echo ok'` can use the existing inventory. Reading its wrapper or copying the inventory is denied. Keep personal files outside the shared workspace.
- Where the service owner's path policy permits it, Unix developer tokens with `read_project_env = true` can use `read peer proj:web/.env` to open a single project file named `.env`. Linux also accepts a standalone foreground `cat web/.env` in sh or Bash, with no redirection, pipeline, stdin or environment overrides. The server checks the file and passes its open descriptor to the system cat. The exception excludes automatic home workspaces, the service home, hidden directories, links, sandbox tokens, detached commands, transfers and writes. Files such as `.env.local` and `.env.prod` remain protected. Contents may include secrets visible to the caller. The default `**/.env` in `deny_paths` still blocks the read. Review workspace scope and owner rules before enabling access.
- In sh and Bash, put literal project exclusions before file operands. Examples include `tar --exclude=web/.env -cf bundle.tar web`, `rsync -a --exclude=web/.env src/ dst/`, `grep -r --exclude=.env needle web` and `rg -g '!web/.env' needle .`. The command check recognizes a limited set of leading options. Other file operands and redirections remain subject to the credential checks.
- The server denies `proxy`, both `fetch` routes, `forward`, desktop access, remote service and workspace management, upgrades, rollback and purge. Restricted commands receive empty standard HTTP(S) and ALL proxy variables. Direct networking remains available.
- Restricted callers can list, read and stop only their own restricted jobs in the same workspace. Rotating the token preserves restrictions, stops its running commands, jobs and transfers, and starts a new job history. Use `policy renew` to extend access without interrupting them. Restricted execution audit entries omit command text. Job data and output may still contain sensitive information.
- When the restricted command scanner rejects a foreground command or a job start, the peer owner can inspect `detail.diagnostic` in `audit/YYYY-MM-DD.jsonl` under the service data directory (UTC). It records the first blocking rule, a fixed redacted snippet and a 1-based line within `command` (including `--script`), interpreter `stdin` or an `environment` value. For example, `date_call` with `date()` on line 3 of `stdin` identifies the pattern without recording the script. The caller still receives the usual denial and exit code 102.

**Site configuration.** For a new dedicated Unix development container, use `agent-cli-x init --development --workspace proj=/work` with one explicit project directory. This generates the example below and replaces the global `**/.env` deny in the template with a read-only project rule. Review path rules before adding more workspaces. Ordinary `init` keeps strict defaults and the global deny. Container names and addresses never determine access.

On an existing instance, upgrade both the issuing CLI and server first. Edit or append these sections in the existing `config.toml`. Avoid `init --force` for migrations. Only one profile per workspace can set `default = true`. Set `read_project_env = false` to disable access. Set it to false or remove it when switching to strict.

```toml
[policy.profiles.development]
workspace = "proj"
preset = "developer"
default = true
read_project_env = true
upload = true
download = false

[[policy.paths]]
path = "proj:**/.env"
allow = "r"
```

An existing `**/.env` in `deny_paths` overrides the read-only rule. Before changing that global deny, review all workspaces and keep scoped denies such as `other:**/.env` for every protected workspace. Path rules also affect full-access file APIs. The `read_project_env` flag in `info B` describes the token grant. Each file still undergoes path checks.

Run `agent-cli-x serve --check` after edits. Restart the service for path or sandbox changes. Issue with `agent-cli-x token add build --restricted --workspace proj`, apply edits to an existing token with `agent-cli-x token set build --profile development`, or narrow it with `agent-cli-x token set build --preset strict --workspace proj`. Tokens store the workspace, preset and permission flags at issuance. Editing a profile or rotating a token preserves the snapshot. Legacy ordinary restricted tokens load as strict. Legacy sandbox tokens retain the sandbox requirement. Changing sandbox or project environment access separates job histories.

**Limits of strict and developer.** Command matching is heuristic. It can miss dynamically generated commands and programs on disk or reject harmless text. Shell commands can access other paths with the service user's permissions. Logs, output and project files may reveal dates or host details. Use this mode only with trusted callers. It provides no OS sandbox, egress isolation or data loss prevention.

**Disposable development directories.** On a 0.0.45+ server, an owner can set `developer_cleanup_dirs = ["proj:build/venv"]` under `[policy]` before any subtables. Use exact workspace paths with forward slashes. No roots, globs or parent components. The default list is empty. Check with `agent-cli-x serve --check` and restart the server.

A developer token can then run `agent-cli-x rm B proj:build/venv -r` to move that entire directory to Trash. This explicitly allows descendants covered by the built-in time data rules (`localtime`, `timezone`, `zoneinfo`) and the exact global `deny_paths` entries `**/*.pem` and `**/*.key`. Only designate disposable trees. Real keys matching these globs would move too. Other deny rules, including scoped patterns, and delete permissions still apply to every entry. Reads, individual files, other targets, strict and sandbox tokens, sync and permanent deletion get no exception. Cleanup requiring the exception needs a working recycle bin and a valid current configuration. It never falls back to copying protected files. Keep the operation ID for owner recovery.

**Linux deployment and diagnostics.** For restricted Linux jobs, absolute login PATH entries take precedence. Missing absolute directories from the service PATH follow in order. The merge skips empty, relative and parent traversal entries. An explicit `--env PATH=...` still overrides the result. Sandbox jobs use their own fixed PATH. Ordinary `--restricted` commands keep the service account's HOME, PATH, tool and configuration paths for Git, Python and user-installed sshctl. They start with a clean environment and omit arbitrary service secrets, agent state variables and the SSH agent socket. Both restricted and sandboxed commands inherit the service's TZ and TZDIR settings. When TZ is unset they use the system time zone. The sandbox makes /etc/localtime available read-only when present. Custom zone files outside the sandbox mounts remain inaccessible. Check dependencies on custom environment variables before updating. Local `--env TZ` and `TZDIR` overrides are refused. To inspect a downstream machine, quote the payload for that machine, e.g. `"$sshctl" exec target -- 'date; hostname'`. Local substitutions and subsequent local commands remain subject to checks. Programs still see real time. Application output and downstream timestamps are preserved for diagnosis.

### Linux command sandbox

Choose `--sandbox` for a dedicated build workspace. It includes restricted checks. It requires Linux, /usr/bin/bwrap with user namespaces and `--disable-userns`, and permission to change to a separate, non-root UID and GID. Do not elevate an existing service to make this work. Use a dedicated project directory with trusted parent directories. Grant the worker traversal and the required project permissions, including for files created by the service. Keep credentials, sensitive files, sockets and unrelated mounts outside the project and system tool directories.

For an existing workspace named `proj`, append this to the owner's config.toml. Replace both sample IDs with dedicated local IDs. Choose `none` for a private network namespace or `inherit` for the service's network access, including loopback. Optional limits apply to CPU seconds and virtual address space **per process**. Use cgroups for aggregate quotas.

```toml
[policy.sandboxes.proj]
uid = 12001
gid = 12001
network = "none"
# cpu_seconds = 300
# address_space_mb = 4096
```

Update both the local CLI and the running service. Run `agent-cli-x serve --check`, restart the service to load the policy and smoke-test a fresh token before sharing. Use one of these commands to issue or change a token.

```bash
agent-cli-x token add worker --sandbox --workspace proj
agent-cli-x token set worker --sandbox --workspace proj
```

A restricted profile may also set `sandbox = true`. The token records the sandbox requirement. The server reads the workspace policy at startup. Missing policy, configuration fallback or launcher failure prevents sandbox execution. A running job keeps its original settings. Check `info B` for the required mode and verify detached jobs with `job logs B ID --follow`.

Each sh/bash command gets the project at `/work`, a fresh HOME and /tmp, private PID, IPC and UTS namespaces, read-only system tools, no capabilities and no new privileges. It receives no personal Git or sshctl configuration. Extra environment keys are limited to CI, NODE_ENV, RUST_LOG, CARGO_TERM_COLOR and PYTHONDONTWRITEBYTECODE. File APIs retain their original service identity and path checks. Shell programs can access everything their worker account can access inside the mounted project, including files excluded by API rules. Use only workspaces whose contents are safe for that worker.

### One-way access

Access is per direction: A can call B only with a token B issued. B never calls back on its own, so if A issues no token to B, B cannot call A directly.

B can still go **through a third machine**. If B may `exec` on C and C holds a token for A, B can run `agent-cli-x exec A …` on C, because commands run as C's user with C's credentials. To stop this, issue B's token on C with `--no-relay`:

```bash
# On C
agent-cli-x token add B --no-relay      # new token
agent-cli-x token set B --no-relay      # or restrict an existing one (no new token needed)
```

New [restricted tokens](#restricted-project-tokens) have this set by default.

B's `exec` and background jobs on C then carry `AGENT_CLI_X_NO_RELAY=B`. Inside them, `agent-cli-x` refuses everything that talks to peers or touches credentials (exit 102): `exec`/`info`/file commands to any peer, `peer`, `token`, `whoami --pair`, `upgrade`, `init`, `serve`. Local read-only commands (`whoami`, `fingerprint`, `doctor` without peer checks, `skill`) still work. B cannot clear the variable with `--env`, and `info C` tells B about the restriction. Only C needs this version; A and B need no change. The default token from `config.toml` cannot be restricted, so give restricted callers their own token.

**This prevents mistakes, not attacks.** A command can unset the variable or read C's `~/.agent-cli-x/peers.toml` directly. For a hard boundary, run a second `serve` on C as a separate low-privilege OS user with its own `AGENT_CLI_X_HOME`, port and binary copy. Give B only that instance, and make sure that user cannot read your home directory and that you never run code B can write.

## Configuration

`~/.agent-cli-x/config.toml` (override the folder with `AGENT_CLI_X_HOME`). The generated file is fully commented. Key parts:

```toml
node_name = "build-01"     # shown to peers; defaults to the hostname
node_id = "4f0c…"          # random 6-hex short ID generated by init
listen = "0.0.0.0:47821"
token = "..."

[workspaces]               # only these directories are reachable
proj = "D:/code/proj"

[policy]
deny_paths = [             # hard deny: no access at all, cannot be re-opened by [[policy.paths]]
  "secrets",               # relative to each workspace root
  "**/.env",               # glob, any depth
  "proj:config/prod",      # only in workspace `proj`
  "C:/Users/me/.ssh",      # absolute
]
deny_commands = ["rm -rf /", "git push --force"]   # word-boundary match
default_timeout_secs = 600
max_timeout_secs = 3600
max_transfer_mb = 2048     # per put/get
max_jobs = 16              # concurrent background jobs
job_timeout_secs = 86400
rm_use_trash = true        # rm moves to the recycle bin; false = back up to ~/.agent-cli-x/backup then delete
net_proxy = false          # true: callers may use this machine as a network exit (see Network proxy)
port_forward = true        # callers may reach this machine's loopback ports (see Port forwarding)
login_env = true           # exec gets the login environment (Linux) / registry PATH added after start (Windows)
posix_tools = "path"       # Windows: "path" | "full" | "off" (see Remote development on Windows)
# posix_dir = "D:/tools/winuxcmd/usr/bin"   # use these POSIX tools instead of detection
# prewarm_shells = 2       # idle PowerShell kept ready for exec; unset = 1 (<16 GB RAM) or 2, set = capped at RAM in GB, 0 = off
prewarm_idle_secs = 600    # release idle warm shells after this long without exec (next exec cold-starts and refills); 0 = keep forever

# CRUD permissions per path (keep these at the end of [policy]).
# allow: r = read (ls/read/grep/get, exec cwd), c = create, u = update (overwrite/edit), d = delete (rm); "" = none
[[policy.paths]]
path = "C:/"               # Windows preset: system drive read-only
allow = "r"

[[policy.paths]]
path = "C:/Users/me/code"  # more specific rule wins: full access here
allow = "rcud"

[[policy.paths]]
path = "proj:releases"     # may add new files, never overwrite or delete
allow = "rc"
```

Path rules (`deny_paths` and `[[policy.paths]]`): relative to each workspace root (`secrets`, `**/.env`), scoped (`proj:config/prod`; `proj:` alone is the workspace root), or absolute (`C:/`, `/etc`); `* ? ** [abc]` globs, case-insensitive on Windows.

How permissions are resolved for a path:

1. The agent-cli-x data folder, or a `deny_paths` match on the path or any parent → no access.
2. Otherwise walk from the path up to the root; the first level with a matching `[[policy.paths]]` rule decides. At that level, rules without wildcards win over glob rules; several rules of the same kind are intersected. (A glob like `**/*.lock` matches the file itself, so it is more specific than a rule on its directory.)
3. No match → full access (`rcud`).

`readonly_paths = [...]` from older configs still works and equals `allow = "r"`. **`exec` commands are not covered by path permissions or `deny_paths`**: they run with the full rights of the user `serve` runs as (shown by `info` as "exec 身份"), limited only by `deny_commands`.

### Performance

`serve` is one process: one thread per admitted connection (up to 64 concurrent, including pending TLS handshakes; excess TCP connections are closed before creating a thread), each `exec` a fresh child process. On Windows the dominant cost is PowerShell startup (pwsh ≈ 0.3 s, Windows PowerShell 5.1 ≈ 2 s), so `serve` keeps `prewarm_shells` idle PowerShell processes started and waiting. A request takes one, hands it cwd/env/command over stdin, and a replacement is started in the background. Every command still runs in its own new process, so nothing leaks between calls; when the pool is empty `exec` falls back to a cold start. Measured locally for `exec "echo hi"` round trips: pwsh 520 ms → 170 ms, 5.1 2.6 s → 0.2–0.9 s. If only 5.1 is installed, installing PowerShell 7 (`pwsh`) helps further. `sh`/`bash`/`cmd` start fast and are not prewarmed. After `prewarm_idle_secs` (default 600) without any `exec` the idle processes are released, so an unused machine holds no extra memory; the next `exec` cold-starts once and refills the pool.

## Security model

Intended for machines you own on a trusted network.

- Traffic is TLS. Clients pin the server certificate fingerprint; a changed fingerprint is a hard error (exit 106).
- Access requires a token: the `default` one from `config.toml`, or a per-caller token from `token add`. Tokens are compared in constant time, and failures are delayed and audited.
- Rollback re-resolves recorded paths before checking permissions and again before applying each entry, rejecting directory symlinks that would leave the workspace.
- File operations are confined to workspaces: canonicalized paths, no `..`, no absolute paths, no symlink/junction escapes, deny-list checked on every ancestor. The agent-cli-x data folder is always denied.
- Path permissions are enforced per operation: `ls`/`find`/`read`/`grep`/`get` and the `exec` working directory need `r`; `write`/`put` need `c` for new files and `u` for existing ones; `edit` needs `u`; `rm` needs `d` on **every** entry it would remove (otherwise nothing is deleted); `rollback` checks the action it performs (restore = `u`, re-create = `c`, remove = `d`). **Path rules apply only to file operations and the initial directory.** With ordinary service-user execution, `exec "cat secrets/x"` or `exec "rm x"` still works, and if `serve` runs as root/Administrator so can `exec "npm install -g …"` into a read-only `/usr`. `info` prints the exec user and whether it is elevated so callers can see this. Protect directories with OS permissions. See [Linux command sandbox](#linux-command-sandbox) for additional execution controls.
- `init` writes OS-specific presets, which you are free to edit:
  - Windows: `C:/` read-only, `C:/Windows/System32/config` denied; commands such as `rd /s /q c:\`, `Remove-Item -Recurse -Force C:\Windows`, `format c:`, `diskpart`, `bcdedit` blocked. **If your workspaces live on `C:`, add a more specific `[[policy.paths]]` rule for them (e.g. `allow = "rcud"`) to allow writes.**
  - Linux: `/bin`, `/sbin`, `/lib*`, `/usr`, `/etc`, `/boot`, `/var/lib`, `/proc`, `/sys`, `/dev` read-only; `/etc/shadow`, `/etc/gshadow`, `/etc/sudoers*`, `/root/.ssh` denied; `rm -rf /etc` (and other system dirs), `--no-preserve-root`, `mkfs`, `reboot` etc. blocked.
  - macOS: `/System`, `/Library`, `/usr`, `/bin`, `/sbin`, `/private/etc`, `/private/var/db`, `/Applications` read-only.
- `deny_commands` is a guard rail against accidents, not a security boundary. So is `token add --no-relay` (see [One-way access](#one-way-access)).
- Workspaces and path rules are guard rails too: any authorized caller can already change files through `exec`, so `workspace add <peer> …` is open to every token, and each change is recorded in the audit log (`"op": "workspace"`). Without configured workspaces the user's home directory is served as `home`; the agent-cli-x data dir inside it is always denied.
- `grep`, `find`, `get` and `ls` skip unreadable paths; `put` refuses to write where it lacks `c`/`u`.
- Background jobs run as the same user; their output lives in `~/.agent-cli-x/jobs/` (7 days). They survive a normal `serve` restart; a job is marked `lost` when its supervisor is gone.
- Every write/edit/put is backed up to `~/.agent-cli-x/backup/` (7 days). All requests are logged to `~/.agent-cli-x/audit/YYYY-MM-DD.jsonl` with the client IP and token name.
- Starting with 0.0.46, `serve` keeps 30 UTC calendar days of audit files by default (today and the previous 29 days). At startup and each UTC midnight it removes older daily files by filename. This includes files created before the upgrade. To change retention, set `audit_retention_days` in `[policy]` before starting the new version. Use `0` to keep all files. This setting does not affect backups, job output or service logs.
- `rm` moves files to the system recycle bin (Windows Recycle Bin, freedesktop Trash on Linux, Trash on macOS), so it is fast and has no size cap; `rollback` restores them from there (Windows/Linux; on macOS restore from the Trash by hand). It refuses to restore over a path that exists again. Trash-backed operations record the exact system entry ID (on Linux also its filesystem identity), so repeated deletion of the same path cannot select an earlier version. Legacy or ambiguous trash records are refused with exit 105 and require manual recovery or deletion in the system recycle bin; their backup metadata is retained. If the recycle bin is unavailable (e.g. a Linux mount without a writable `.Trash` dir) or `rm_use_trash = false`, it falls back to backing up to `~/.agent-cli-x/backup/` and deleting, limited to `max_transfer_mb`. `rm --permanent` skips both and cannot be undone. `purge <op_id>` permanently deletes an earlier `rm`'s recycle-bin entries (needs `d` on the original paths) and removes the operation's backups, freeing the space without waiting for the 7-day cleanup.
- `serve` writes its own log (startup, token reloads, upgrades, internal errors, panics) to `~/.agent-cli-x/serve-logs/` (7 days) as well as to stderr. When it runs at boot with no console, check this log first.

## Start at boot (recommended)

A peer is only reachable while its `serve` is running, and once it is down nobody can restart it remotely. **Set up autostart on every machine.** Run `serve` **as your own user**, not as SYSTEM/root, so commands see your toolchain and logins. You (or your agent) can apply the snippets below as-is.

**Linux (systemd user unit)**

```ini
# ~/.config/systemd/user/agent-cli-x.service
[Unit]
Description=agent-cli-x serve
After=network-online.target

[Service]
ExecStart=%h/.local/bin/agent-cli-x serve --foreground
Restart=on-failure
RestartSec=5
# keep background jobs running when serve restarts or is upgraded
KillMode=process

[Install]
WantedBy=default.target
```

```bash
systemctl --user daemon-reload
systemctl --user enable --now agent-cli-x
sudo loginctl enable-linger $USER   # start at boot and keep running after logout
```

**Windows (Task Scheduler)**, logged in as the user that should run `serve`: `agent-cli-x autostart enable --firewall`, then `agent-cli-x serve`. It registers the task below and allows the program through the firewall. To do it by hand, from an elevated PowerShell:

```powershell
$exe       = (Get-Command agent-cli-x).Source
$action    = New-ScheduledTaskAction -Execute $exe -Argument 'serve --foreground'
$trigger   = New-ScheduledTaskTrigger -AtStartup
$principal = New-ScheduledTaskPrincipal -UserId "$env:USERDOMAIN\$env:USERNAME" -LogonType S4U -RunLevel Limited
$settings  = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) `
               -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries `
               -RestartCount 999 -RestartInterval (New-TimeSpan -Minutes 1) -MultipleInstances IgnoreNew
Register-ScheduledTask -TaskName agent-cli-x -Action $action -Trigger $trigger -Principal $principal -Settings $settings
Start-ScheduledTask -TaskName agent-cli-x

# allow the program once (unlike a port rule, it keeps working after `set-port`; upgrades keep the same path)
& $exe firewall open
```

Why these settings: Task Scheduler's defaults stop a task after 3 days and skip or stop it on battery power. `S4U` runs it at boot without anyone logged in, with no console window and no stored password. The trade-off is that the task has no network credentials, so mapped drives and Credential Manager logins are unavailable to `exec`. If you need them, use `-AtLogOn` with `-LogonType Interactive` instead. That variant only starts after you log in and shows a console window, and closing the window stops `serve`.

For a manual windowless start, run `agent-cli-x serve`; `agent-cli-x stop` ends it. `stop` exits with code 0, so `Restart=on-failure` and the Task Scheduler restart setting leave it stopped, but autostart starts it again at the next boot: disable it with `systemctl --user disable agent-cli-x` or `Disable-ScheduledTask -TaskName agent-cli-x`. For windowless autostart, use the `S4U` task above. Use `serve --foreground` in Task Scheduler/systemd actions so the manager tracks the actual server and can restart it on failure; default background mode exits the launching process after startup. Update existing task actions/unit files to add `--foreground` when upgrading.

After a reboot, run `agent-cli-x doctor` on the machine. On Windows it flags a task that will stop after 72 hours, a task that stops or won't start on battery, a task that launches a different binary path, and a missing firewall rule. On Linux it flags a unit that isn't enabled and linger that is off. Also run `agent-cli-x info <peer>` from another machine to confirm the peer can be reached.

## Exit codes

Remote exit codes pass through. agent-cli-x's own errors: 100 connect, 101 auth, 102 policy denied, 103 not found, 104 timeout, 105 conflict, 106 fingerprint, 107 local/remote I/O error, 108 other, 109 config (e.g. unknown peer, missing config), 110 bad arguments, 111 busy, 112 desktop unavailable, 113 unsupported (OS, or the peer is too old for this command: run `upgrade`). `grep` and `find` exit 1 when nothing matches; `job logs` exits 137 for a killed job. `upgrade` / `restart` exit 104 when the restart was issued but the peer hasn't come back yet.
