---
name: agent-cli-x
description: Run commands, search, read/edit, sync/transfer files, forward ports and capture Windows desktops on another registered machine (peer) through agent-cli-x. Use when a task needs to build, test, inspect logs, or change code on a remote Windows/Linux server instead of the local one.
metadata:
  version: "0.0.29"
---

# agent-cli-x

Skill version 0.0.29; if a command or flag here is rejected, compare `agent-cli-x --version` and refresh this file from `agent-cli-x skill`.
`peer list [query]` (cached OS/shell), `info B` (workspaces, rights `path=rcud`, installed tools, `@all` = overview).
Paths: `ws:rel/path` (`proj:src/a.rs`, root `proj:`; no prefix = default ws). Absolute, `..`, denied or missing rights → 102: never bypass with `exec`. More dirs: `workspace add B <name> <dir> [--default] [--allow rcud]`; never hand-edit a peer's config.

```bash
agent-cli-x exec B --cwd proj:web --timeout 1200 "pnpm build"  # options BEFORE the command; exit code passes through
agent-cli-x exec B --script ./s.sh            # multi-line / tricky quoting: local script file
agent-cli-x exec B --out d.patch "git diff"   # full stdout into a local file, not truncated; --stdin in.sql feeds stdin
agent-cli-x exec B --detach "cargo test"   # then job logs B <id> --follow | job list B | job kill B <id>
agent-cli-x exec B,C "git pull"            # or @all, parallel
agent-cli-x find B "*.rs" proj:src ; agent-cli-x grep B "fn main" proj:src --glob "*.rs" -C 2   # -l -c -i -F; exit 1 = none
agent-cli-x read B proj:a.rs#100:200 proj:b.rs -n ; agent-cli-x ls B proj:src --depth 2
agent-cli-x edit B proj:a.rs --old "a" --new "b"   # --all; --edits f.json|- for [{"old","new","all"?}], all or nothing
agent-cli-x write B proj:notes.md --from ./notes.md ; agent-cli-x rm B proj:tmp -r   # rollback B <op_id> undoes write/edit/put/rm/sync
agent-cli-x sync B ./web proj:web [--delete]   # push changed files only (.gitignore honored); --pull brings B's changes back
agent-cli-x put B ./dist proj:web/dist ; agent-cli-x get B proj:logs ./logs ; agent-cli-x cp A dl:pkg B home:
agent-cli-x forward B 5173 -- curl -s localhost:5173   # B's loopback port here while the command runs
agent-cli-x proxy B -- pnpm install        # runs HERE, downloads via B (needs `network proxy: enabled`)
agent-cli-x desktop windows B ; agent-cli-x desktop screenshot B --out ./s.png   # Windows, policy.desktop_capture
agent-cli-x upgrade B --latest             # on a version-mismatch / 113 hint; self-update = this machine
```

## Output is bounded (also `--json`)

`exec`/`job logs`: head + tail 100 lines / 16KB each, full log kept locally. `read` w/o end: 2000 lines / 64KB, continue with `--lines N:`. `ls` 500, `find`/`grep` 200, `sync` 30 paths, all with totals; page with `--offset`, widen with `--max`/`--full`. Locate with `find`/`grep -l`, then `read --lines` around the hit.

## Rules

- Non-interactive (empty stdin, `CI=1`): pass `-y`/`--yes`, or it hangs to timeout (104 kills the tree; use `--detach` for long work).
- Fresh shell per `exec`: use `--cwd`/`--env`. Windows default `pwsh`: `pwsh+tools` has grep/sed/head/tail/wc/xargs but PowerShell ls/cat/rm/cp/mv/sort; `pwsh+posix` makes those POSIX too; `--shell bash` = Git Bash.
- `sync` remembers the last sync: files changed only on the other side are left alone (reported), changed on both = 105 and nothing changes. Pull before pushing again; `--force` makes the receiving side match.
- Delegating to an agent on B (`info` lists codex/claude): `sync`, `exec --detach --script task.sh` writing its answer to a file, `read` that file, `sync --pull`.
- `read` before `edit`; `--old` must match once. `--expect-sha` (from `read --json`) for concurrent safety. `rm --permanent` only when asked.
- `exec` has the `serve` user's full rights: don't touch read-only/denied paths with it unless asked, and say so.
- Don't run `agent-cli-x` inside a peer's `exec` or read its `~/.agent-cli-x`; on `not allowed to relay` stop. Unreachable (100): `doctor`.

Exit codes: other = remote command · 100 connect · 101 token (ask a human) · 102 denied · 103 not found · 104 timeout · 105 conflict · 106 fingerprint (ask a human, never re-register) · 107 I/O · 108 internal · 109 config/unknown peer · 110 bad args · 111 busy · 112 desktop locked · 113 unsupported / peer too old · 137 killed
