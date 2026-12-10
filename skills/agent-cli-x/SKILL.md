---
name: agent-cli-x
description: Run commands, search, read/edit, sync/transfer files, forward ports and capture Windows desktops on another registered machine (peer) through agent-cli-x. Use when a task needs to build, test, inspect logs, or change code on a remote Windows/Linux server instead of the local one.
---

# agent-cli-x

Remote commands/files over pinned TLS. Put `agent-cli-x` on `PATH`.

```bash
agent-cli-x peer list [query]  # cached name/id, OS/arch, shell; filter by name/IP/OS/remark, exit 1 = none
agent-cli-x info <peer>        # live permissions, workspaces, jobs; @all = online peers
```

Paths: `workspace:relative/path` (`proj:src/main.rs`, root `proj:`); omit the prefix for a default workspace. Absolute paths, `..`, denied paths and missing CRUD rights (`info`: `path=rcud`) fail with 102. Never bypass with `exec`. Need another dir: `agent-cli-x workspace add B <name> <dir> [--default] [--allow rcud]` (B restarts serve; a peer with none configured serves its home dir as `home`). Never hand-edit a peer's config.

## Commands

```bash
agent-cli-x exec B --cwd proj:web --timeout 1200 "pnpm build"  # options BEFORE the command; exit code passed through
agent-cli-x exec B --script ./check.sh        # multi-line / tricky quoting: write a local file, no nested escaping
agent-cli-x exec B --detach "cargo test"      # long jobs; then: job logs B <id> --follow | job list B | job kill B <id>
agent-cli-x exec B --stdin q.sql "psql app"   # local file (`-` = pipe) → remote stdin, ≤8MB
agent-cli-x exec B,C "git pull"               # or @all; parallel, grouped per peer, exit 0 only if all succeed
agent-cli-x find B "*.rs" proj:src            # files by name, newest first; exit 1 = none
agent-cli-x grep B "fn main" proj:src --glob "*.rs" -C 2  # -i -F; -l files only; -c counts; exit 1 = none
agent-cli-x desktop windows B --title Codex --max 10  # Windows; policy.desktop_capture = true
agent-cli-x desktop screenshot B --out ./shot.png      # saved on THIS machine; --window ID / --region X,Y,W,H
agent-cli-x ls   B proj:src --depth 2
agent-cli-x read B proj:src/main.rs --lines 100:200 -n
agent-cli-x read B proj:a.rs proj:b.rs#10:80   # several files, one shared window; image paths download locally
agent-cli-x edit B proj:src/main.rs --old "a" --new "b"   # --all
agent-cli-x edit B proj:src/main.rs --edits - <<'EOF'  # or --edits f.json; multi-line/several, in order, all or nothing
[{"old": "fn a()", "new": "fn b()"}, {"old": "x", "new": "y", "all": true}]
EOF
agent-cli-x write B proj:notes.md --from ./notes.md       # or --content / stdin
agent-cli-x sync B ./web proj:web --delete  # mirror a dir: only changed files (sha256), honors .gitignore; --dry-run
agent-cli-x put B ./dist proj:web/dist --exclude node_modules ; agent-cli-x get B proj:logs ./logs
agent-cli-x cp A dl:pkg B home:               # peer → peer, streamed, nothing kept locally
agent-cli-x proxy B -- pnpm install           # runs HERE, downloads exit via B's network
agent-cli-x forward B 5173 -- curl -s localhost:5173  # B's loopback port here while the command runs; 15173:5173 = other local port
agent-cli-x rm B proj:build/tmp -r            # to recycle bin; rollback B <op_id> undoes write/edit/put/rm
agent-cli-x upgrade B --latest                # on a `version mismatch` / `X available` hint (downloads the GitHub release); `self-update` updates this machine
agent-cli-x restart B ; agent-cli-x set-port B 48000   # never hand-edit a peer's config/firewall for these
```

## Keep output small

- Bounded output (also JSON): `exec`/`job logs` share head + tail 100 lines / 16KB each (multi-peer: 50 / 8KB each); any cut retains a full local log. `read` without an end: ≤2000 lines / 64KB, 2000 chars/line; follow `next_start`/the `--lines N:` hint, use the printed `get` command for clipped lines. `ls` ≤500 entries, `find` ≤200 paths (newest first), `grep` ≤200 matches / 300 chars; pages ≤60KB of entries; `sync` lists ≤30 changed paths (plus totals). Continue with `--offset` / `next_offset`; `--max` changes the count, `--full` removes byte/line clipping.
- Locate with `find` / `grep -l` first, then `grep -C` or `read --lines` around the hit. Avoid reading whole large files or `ls --depth` on big trees.
- `--json` for fields (`sha256`, `op_id`, job id); `--full` for essential trimmed text. Full JSON caps at 1MB (multi-peer full: 8MB/peer); remainder stays in the log.

Desktop: physical-pixel coordinates; default 50 windows / 32KB, titles 200 chars; screenshot <=1600px longest edge / 1MB PNG. `--full` keeps original pixels (<=64M pixels / 32MB). Captures displayed pixels, including overlap; never activates windows. On desktop policy denial (102), stop; do not substitute exec capture scripts.

Proxy (slow local downloads): needs `network proxy: enabled` in `info` (owner sets `policy.net_proxy = true`; 102 otherwise). Only programs honoring `HTTP(S)_PROXY` use it (npm, pnpm, pip, uv, cargo, https git, curl); the stderr summary's `no connections` means it was bypassed. Domestic mirrors may be faster without it.

## Rules

- Non-interactive (empty stdin, `CI=1`): pass `-y`/`--yes`/`--no-edit`, or it hangs until timeout.
- Fresh shell per `exec`: use `--cwd`/`--env` or chain steps. Default: Windows `pwsh`, Linux `sh` (`--shell cmd|bash|...`; Windows bash = Git Bash, never WSL).
- Windows shell `pwsh+tools`: grep/sed/head/tail/wc/xargs work, but ls/cat/rm/cp/mv/sort are PowerShell; `pwsh+posix`: those are POSIX too. `info` lists installed tools (git, node, cargo...).
- Prefer file commands: they respect .gitignore, deny rules, permissions and support rollback.
- `read` before `edit`; `--old` must match once (trailing spaces / smart quotes / dashes are tolerated). `write` creates parent dirs. For concurrent safety pass `--expect-sha` from `read --json`.
- `rm --permanent` only when the user asks; to free space after `rm`, use `purge <peer> <op_id>`.
- Timeout kills the process tree (exit 104); raise `--timeout` or use `--detach` for anything over a few minutes.
- `exec` runs with the full rights of the `serve` user. Do not use it to change read-only/denied paths unless the user asked for exactly that, and say so.
- No relaying: don't run `agent-cli-x` inside a peer's `exec` unless asked, never read a peer's `~/.agent-cli-x`. On `not allowed to relay` stop and tell the user.
- Unreachable peer (100): run `doctor`. `serve` defaults to background (windowless, returns once ready); use `serve --foreground` for service managers/debugging; `stop` ends the local serve (local only). Autostart and legacy trash recovery: see README.

## Exit codes

other = remote command's code · 100 cannot connect · 101 bad/expired token (authorization code: ask a human to renew) · 102 denied by policy · 103 not found · 104 timeout (upgrade/restart: not back yet, check `info` later) · 105 conflict (edit match / sha / jobs running on upgrade) · 106 cert fingerprint mismatch: ask a human, never re-register · 107 I/O · 108 internal · 109 config (unknown peer) · 110 bad arguments · 111 busy · 112 desktop unavailable (unlock/connect user session) · 113 unsupported (OS, or peer too old: `upgrade`) · 137 job killed
