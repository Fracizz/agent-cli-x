# Changelog

Chinese version: [CHANGELOG.zh-CN.md](CHANGELOG.zh-CN.md). Every release needs an entry in both files; the release workflow combines them into bilingual release notes.

## 0.0.48

- New restricted tokens can no longer use this machine's saved peers by default. Pass `--allow-relay` to `token add` or `token set` if a restricted caller needs them. Existing restricted tokens keep their setting. Check them with `token list` and change them with `token set NAME --no-relay`.
- `policy` refuses to lock `write` while `exec` stays available without a Linux sandbox, because commands could still write files. Lock `exec` first. `policy status` warns about tokens already in this state.
- Granting permissions or allowing relay no longer stops running commands, jobs and transfers, and neither does a `tokens.toml` that cannot be parsed. They still stop when their own access is withdrawn or expires, or when the token is rotated.

## 0.0.47

- Owners can lock, temporarily grant, or revoke execution, write, upload, download, and network permissions on restricted tokens. `policy` also shows current permissions and audit history and can renew a valid restricted pairing.
- New named tokens expire after 90 days by default. Authorization codes default to four hours and accept durations from one second through 90 days. Existing permanent tokens keep their lifetime. The Windows pairing dialog supports the new durations.
- Linux peers can opt into requiring a sandbox for restricted tokens and approve fixed owner-defined actions. A separate opt-in supports sandboxing inside an isolated rootless container.

## 0.0.46

- Restricted command denials now include the rule, input source, line number and a redacted snippet in the peer audit log. Client errors and permissions are unchanged.
- The peer keeps 30 UTC days of audit files by default. Set `audit_retention_days` in `[policy]` before upgrading to change the period or use `0` to keep all files.

## 0.0.45

- Owners can list exact disposable directories in `[policy].developer_cleanup_dirs`. Developer tokens can move a listed tree to Trash with `rm -r` even when dependencies bundle time zone data, PEM files or keys covered by the default patterns.
- The list starts empty. Reads, permanent deletion, strict and sandbox access are unchanged. Other deny rules and delete permissions still apply. Cleanup using this exception requires Trash and retains the operation ID for owner recovery.

## 0.0.44

- Choose strict, developer or Linux sandbox access when issuing restricted tokens. Site owners can set a default per workspace and customize transfers and project environment access. Windows invitations show the selected preset and permissions.
- Use `init --development` for a new dedicated Unix development container. Developer tokens can read individual project `.env` files when owner rules permit. Linux also supports a standalone foreground `cat` in sh or Bash. Keep secrets outside shared workspaces. Only the Linux sandbox provides OS isolation.
- Restricted shell checks recognize common literal project exclusions for tar, rsync, grep and rg. Other file operands, redirects and service credentials remain protected.
- Upgrade the issuing CLI and server before using new profiles. Existing restricted tokens remain strict unless they require a sandbox. Apply a site profile with `token set NAME --profile PROFILE`. Renewal preserves the existing permissions.

## 0.0.43

- Restricted Linux commands and detached jobs can find installed tools such as `sshctl` even when a login profile replaces `PATH`. Login directories take precedence. The agent appends missing absolute directories from the service path and skips duplicates, empty entries, relative paths and paths containing `..` components.
- Explicit `PATH` overrides and the fixed sandbox path keep their existing behavior.

## 0.0.42

- Restricted commands and detached jobs reject common attempts to inspect the local home directory, read credentials, export the SSH inventory or redirect output to sensitive paths. File operations now protect additional credential files and shell histories.
- Installed Git and sshctl tools can still use existing credentials. Quoted downstream commands remain separate from local checks. Project templates such as `.env.example` remain accessible.
- These checks inspect command text and can miss dynamically generated paths or programs on disk. Restricted commands still run as the service user. Use `--sandbox` when operating system isolation is required.

## 0.0.41

- Linux restricted commands and detached jobs inherit the service time zone and keep development tool paths while dropping unrelated service environment variables. Quoted sshctl commands can query downstream hosts. Checks still cover local substitutions and common host queries.
- Added optional Linux command isolation with `token add/set --sandbox --workspace NAME` and `[policy.sandboxes.NAME]`. Bubblewrap uses a separate non-root identity, a project mount, a fresh home and temporary directory, configurable networking and optional per-process limits. A failed sandbox launch never falls back to service-user execution.
- Existing restricted tokens retain service-user execution. Check custom environment dependencies before upgrading. Use a dedicated workspace without secrets for sandboxed tasks. Shell programs can read accessible project files and real time.

## 0.0.40

- Restricted tokens catch more host time queries, including JavaScript `Date()` and Python `time.asctime()`. Source searches, fixed date conversions and common downstream commands trigger fewer false alarms. Local shell expansions still receive checks. Restricted mode remains opt-in and does not sandbox commands.
- `peer list` and the Windows desktop show the restricted workspace. Refresh with `info` after permission changes to clear cached host details. Restricted invitations use a random alias and show the owner the local path and bulk transfer permissions.
- Restricted file operations keep the operation ID for owner recovery and no longer suggest unavailable rollback or purge commands. The desktop hides unavailable upgrade and restart actions.
- The bundled agent guide now requires explicit user intent to use agent-cli-x.

## 0.0.39

- The CLI and Windows desktop can join Hubs over secure WebSockets (`wss://`). Use `hub join` with the Hub join key, or paste the invitation into the desktop app.
- Deploy a Hub with Cloudflare Workers Free, a SQLite Durable Object and a `pages.dev` endpoint. See the [Cloudflare Pages Hub setup](https://github.com/Fracizz/agent-cli-x/blob/v0.0.39/docs/reference.md#cloudflare-pages-hub).
- Clients still prefer direct peer connections and can fall back to the Hub relay when the peer is unreachable and inbound relay is enabled. Peers continue to verify pinned certificates and pairing tokens across the relay.

## 0.0.38

- Enable restricted mode for a named token with `token add` or `token set` and `--restricted`, or select it in the Windows invitation dialog. Existing tokens keep their permissions. Named profiles can customize uploads and downloads.
- Restricted tokens limit file operations to one workspace, hide host details and other callers' jobs, and disable proxy, fetch, port forwarding, desktop access and remote administration.
- General commands still run. The peer checks common local time, time zone, identity and network queries in commands, scripts, interpreter input and background jobs. Downstream queries such as `ssh target date` remain available. These checks help prevent mistakes and provide no OS isolation.

## 0.0.37

- Automatic pairing invitations skip recognized proxy adapters. VPNs and external Hyper-V switches remain eligible.
- Pairing skips duplicate addresses and non-loopback IPv4 addresses assigned to the caller before connecting. The CLI and desktop app explain how to use a reachable IP or the Hub relay when no usable address remains. Fingerprint verification is unchanged.

## 0.0.36

- Windows invitations now prefer the LAN address of an external Hyper-V switch over VPN adapters, even when a VPN takes over the default route.
- CLI and desktop invitations can include up to three backup IPv4 addresses on the same port. Pairing tries them in order on connection failure, checks the same certificate fingerprint before sending credentials and saves only the working address. A fingerprint mismatch or authorization failure stops pairing.
- For older clients, select a single address in the desktop app or remove the trailing `--fallback` option and its value.

## 0.0.35

- Moved desktop navigation back to a left sidebar, grouped into Remote machines and This PC. Settings, updates and this PC's status stay at the bottom.
- Removed the banner from the desktop Machines page so machines appear higher up. Add machine, Invite to this PC and Refresh are now in the top-right corner.

## 0.0.34

- Removed repeated page titles and descriptions from the desktop app to give content more room. The Activity and Jobs pages now put filters and Refresh on the same row.

## 0.0.33

- The desktop machines page has a new look, with a summary banner and a choice of cards, list or diagram. Your choice is saved.
- Updating a single machine from the desktop app now always asks first, because its service restarts and foreground commands are interrupted.
- `fetch` can now save to disks without hard links, such as exFAT and FAT32 USB drives. Previously the finished download was deleted. If the file can't be created, the verified download is kept and the error shows its path.
- `fetch` prints a progress line to stderr every 30 seconds during slow downloads.

## 0.0.32

- Open Settings → About Agent CLI X to see the desktop and CLI versions, copy both versions in one click, and check for updates. Copied text excludes the local CLI path.
- Open the project home page, documentation, releases and issue tracker directly from the desktop app. Documentation follows the selected interface language.

## 0.0.31

- The Windows desktop app now draws its interface directly with MyGo. The portable EXE includes the matching CLI and no longer requires WebView2.
- Manage machines, pairing, access, Hub connections and tasks with native controls. Use Ctrl+K to jump between views, including the device graph and diagnostics.
- Startup and firewall setup and AI skill installation are now opt-in during onboarding. Existing pairings remain available. Layout and onboarding preferences saved in the old web interface may need to be set again.

## 0.0.30

- Add resumable downloads with `fetch` via a proxy or a peer, with retries and SHA-256 verification.
- Add `--smart` log summaries, incremental job logs and clearer job outcomes. Report local log write failures and preserve repeat counts.
- Group CLI help by task and update the bundled skill with guidance on retrieving full output.
- Add Hub relay support, deployment examples and desktop connection diagnostics. Bundle the matching CLI in the Windows desktop app.

## 0.0.29

- The Windows desktop app now shows update progress in a separate native window until the new version is ready. Failed updates keep the result visible.
- Settings now has separate controls for starting the local service at boot and opening the tray at sign-in. Diagnostics detect disabled boot triggers and tasks that require sign-in.
- Invitations now default to four hours. Pairing can use the machine's IP address and hostname, and updating an invitation preserves existing peer settings.

## 0.0.28

- Desktop app for Windows (`agent-cli-x-desktop-v*-x86_64-windows.exe`): a single portable exe with the CLI built in, no installer. Shows which machines are online, pairs machines by pasting one command, follows background jobs, lists what callers did on this machine and undoes file changes, shows which machines can reach each other one-way or both ways (list or diagram), joins or hosts a hub, and repairs start-at-boot and firewall settings with one UAC prompt. Lives in the tray and notifies when a machine goes offline or a job ends. The interface is available in English and Chinese.
- `autostart status|enable|disable` manages the Windows boot task that previously had to be pasted into PowerShell; `enable --firewall` also adds the inbound rule with the same UAC prompt. `doctor` now points to it. `--hub` does the same for `hub serve`, so a Windows machine can host a hub.
- `info --json` reports `reverse`: whether the peer can also access this machine, and with which token (needs 0.0.28 on both).
- `hub invite` on a machine that joined a hub prints that hub's join command.
- `peer add` / `peer set --token -` and `hub join --key -` read the secret from stdin, keeping it out of the process list.
- `rollback @local <op_id>` undoes a change that a caller made on this machine.

## 0.0.27

- macOS: prebuilt releases for Apple silicon and Intel (`aarch64-macos`, `x86_64-macos`); `self-update` and `upgrade --latest` work for Mac peers. On macOS, `rm` moves files to the Trash, which `rollback` and `purge` cannot handle automatically: restore or delete them in Trash by hand. Autostart is not checked by `doctor`.
- Fixed: when the caller read slowly (large `exec --full` output, slow network), the end of the output could be silently dropped 2 s after the command exited.

## 0.0.26

- Hub: an address book for machines whose IP changes. `hub serve` runs it on one machine with a fixed address; `hub invite` prints the `hub join` command for the others. A joined machine's `serve` reports its address at startup and within 10 s of a change. When a registered peer is unreachable, or another machine now has its address, the caller asks the hub, checks the peer's pinned fingerprint at the new address, updates `peers.toml` and runs the command once, with one stderr line (`B moved old -> new`).
- The hub stores only certificate fingerprints, machine names and addresses: no peer tokens, and no traffic passes through it. A machine proves its fingerprint with its TLS key, so it can only register itself. If the hub is down, peers whose address hasn't changed work as before.
- `hub status` and `doctor` show whether the hub is reachable and the address it has for this machine. Both the caller and the moved machine need 0.0.26; without `hub join` nothing changes.

## 0.0.25

- `upgrade --latest` / `self-update` no longer hang on a slow or stuck download: the release download stops after 30 s without data or 5 minutes in total, says how far it got and suggests `agent-cli-x proxy <peer> -- ...` or `--binary`. A slow download prints a progress line every minute. Errors name the release URL instead of GitHub's long signed redirect.

## 0.0.24

- `sync --pull`: bring a peer directory's changes back into the local directory (only changed files; replaced or deleted local files are backed up in `~/.agent-cli-x/sync-backup/` for 7 days).
- `sync` remembers each sync and compares three ways: a file changed only on the receiving side is left alone and reported, a file changed on both sides is a conflict (exit 105, nothing is changed). `--force` makes the receiving side match the sending side. Peers before 0.0.24 still accept plain pushes, with a hint that they can't detect their own changes.
- `exec --out <file>`: the command's stdout goes completely into a local file (no head/tail cut) and only a one-line summary is printed, e.g. `exec B --out fix.patch "git diff"`.
- `info` lists AI coding CLIs (`codex`, `claude`, `gemini`); README describes delegating a task to an agent on a peer.
- The agent guide (`SKILL.md`) is shorter: about 4KB instead of 7KB.

## 0.0.23

- `sync <peer> <local-dir> <dest> [--delete] [--dry-run]`: incremental mirror of a local directory. A manifest (path, size, sha256) is compared on the peer and only new or changed files are uploaded; honors `.gitignore`, skips `.git`. `--delete` removes extra peer files except those ignored by either side's `.gitignore`; uploads and deletions are one operation for `rollback`. Lists at most 30 changed paths after the totals.
- `forward <peer> <port|local:remote>... [-- <command>]`: reach TCP ports on the peer's loopback (dev servers, debuggers, databases) from `127.0.0.1` here, while a command runs or until stopped. On by default; the peer owner can refuse it with `[policy] port_forward = false`.
- `exec --stdin <file|->`: feed local data (up to 8MB) to the remote command's stdin. Uses a new endpoint, so an older peer fails with 113 instead of silently ignoring the input.
- Windows peers: POSIX tools (WinuxCmd, uutils coreutils, busybox, Git for Windows, MSYS2) are detected and appended to `exec`'s PATH (`posix_tools = "path"`); `"full"` also points `ls`, `cat`, `rm`, `cp`, `mv`, `sort`, `find` ... in PowerShell to them. Multi-call programs get per-command hard links. `peer list` / `info` show `pwsh+tools` / `pwsh+posix`.
- Windows: `--shell bash` / `sh` use Git Bash or MSYS2 instead of WSL's `System32\bash.exe`; every `exec` sees PATH entries added to the registry after `serve` started.
- Linux: `exec` gets the login shell's environment (PATH from `~/.profile` / `~/.bashrc`: nvm, rustup, Go ...), captured once at startup (`login_env = true`).
- `info` lists installed dev tools (git, rg, python, node, cargo, go, docker ...).
- A command the peer is too old for now exits 113 (unsupported) with the `upgrade` command, instead of 103.
- PowerShell output piped to native programs no longer starts with a BOM on Windows PowerShell 5.1.
- Prebuilt Linux aarch64 (musl) releases; `upgrade --latest` / `self-update` pick them up.
- `init` writes `login_env`, `posix_tools` and `port_forward`; older versions can't read such a `config.toml`, so don't downgrade a peer after re-initializing it.

## 0.0.22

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

- Pairing commands (`init`, `whoami --pair`, `token add/rotate`) no longer pick a VPN/proxy TUN address when the system route goes through it: local interfaces are ranked by gateway, adapter type and name. Other candidate IPs are printed on stderr (JSON: `other_ips`).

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

## 0.0.9

- `find <peer> '<glob>' [dir]` lists files by name, newest first (a pattern without `/` matches at any depth); 200 paths by default (`--max`).
- `grep` gains `-C/-A/-B N` context lines, `-l` (matching files only) and `-c` (match count per file); context lines count toward the 60KB budget.
- `edit --edits <file|->` applies a JSON array `[{"old","new","all"?}]` in order, all or nothing.
- Includes the 0.0.7/0.0.8 `--offset` pagination for `ls` and `grep`.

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

## 0.0.6

- User-facing hints and error messages are now in English.
- `node_id` is a 6-character short ID to save tokens.

## 0.0.5

- Stable release of the 0.0.5 betas.
- The Windows archive's `.sha256` file uses LF line endings, so `sha256sum -c` works on Linux.

## 0.0.5-beta.2

- The listener no longer relies on connecting back to itself to shut down (periodic stop-flag polling), so the old port is released after `set-port` even when a local firewall blocks loopback connections.
- `set-port` confirmation failures show only the first sentence of the underlying error.
- The `KillMode` hint gives the `daemon-reload` command for system or user units.

## 0.0.5-beta.1

- `restart`: restart a peer's `serve` without replacing the binary. `upgrade`/`restart` pre-check the config first and refuse a bad one (exit 109).
- `set-port`: listen on the new port, confirm through it, then switch; rolls back automatically when unreachable, no restart needed.
- `peer set --addr/--token` and `serve --check`.
- When `config.toml` is invalid, `serve` falls back to `config.toml.last-good`; `info`/`doctor` report the config error.
- Background jobs are supervised by a separate `job-run` process and survive `serve` restarts and upgrades (systemd `KillMode=control-group` still needs `--force`; `doctor` explains the fix).
- Windows kills process trees child by child, fixing leftover grandchildren under Store pwsh.
- `upgrade`/`restart` wait for the peer to come back (Windows peers: 150 s plus one recheck; exit 104 if unconfirmed).
- Handshake failures explain the cause; the firewall hint recommends a per-program rule.
- Output limits: head/tail truncation for `exec`/`job logs`, default caps for `read`/`ls`/`grep`.
- Tags containing `-` are published as pre-releases.

## 0.0.4

- `cp` between two peers streams through this machine without touching disk; falls back to a local temp copy when the target runs an older version.
- `purge` permanently removes the recycle-bin entries and backups of one operation; recycle-bin lookup picks the earliest entry in a `[since, until]` window.
- `exec --script` runs a local script file (or stdin), stripping the BOM and normalizing to LF.
- `info` reports the exec identity, elevation, features and caller restrictions.
- `token add/set --no-relay`: a restricted caller can't use agent-cli-x from its `exec` to reach other nodes or manage credentials (guards against AI mistakes, not a security boundary).
- `peer list` fills in missing system info automatically; peers that can't be reached are not retried for 24 hours.

## 0.0.3

- Multi-machine operations: `serve` logs, pairing and per-caller tokens, version checks, remote `upgrade`, multi-peer `exec` and `doctor` self-check.
- `peers.toml` caches each peer's OS, arch and shell, so `peer list` shows them without an extra `info` call.
- Prewarmed shell count follows memory (one per 4 GB, 1–4); an emptied pool refills in parallel.
- Path permissions split into CRUD (`r/c/u/d`, most specific rule wins); `init` writes OS-specific presets (read-only system dirs, denied secrets, dangerous-command blacklist).
- `rm` moves to the recycle bin by default (restorable with `rollback`); `--permanent` deletes for good.
- Fixed an occasional connection reset when `put` fails.

## 0.0.2

- Default port changed to 47821; README recommends and documents start-on-boot.
- Prewarmed PowerShell pool lowers `exec` latency (pwsh round trip 520 ms → 170 ms; PowerShell 5.1 about 2.6 s → 0.2–0.9 s).
- Fixed CLIXML-serialized stderr on Windows PowerShell 5.1, leftover empty directories after rolling back `put`/`write --mkdir`, and `job kill` returning before the job ended; `init --json`; documented exit codes 107/108/109.

## 0.0.1

First public release of agent-cli-x: let AI agents on several machines run commands and read/write files on each other.

- Single binary; TLS with certificate fingerprint pinning plus tokens.
- `exec` with streaming output and timeout that kills the process tree; `ls`/`read`/`write`/`edit`/`rollback`; `put`/`get` transfers; `grep`; background jobs; machine `node_name`/`node_id`.
- Workspace boundaries, blacklisted directories and commands, backups and audit log; ships with an Agent Skill.
