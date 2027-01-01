---
name: agent-cli-x
description: Use only when the user explicitly mentions agent-cli-x or authorizes its use for the current task. Run commands, inspect logs, search or edit files, sync code, fetch downloads, forward ports and view Windows desktops on registered peers.
metadata:
  version: "0.0.46"
---

# agent-cli-x

Use this skill and run `agent-cli-x` only when the user explicitly mentions it or authorizes its use for the current task. A request to work on a remote machine does not by itself authorize `agent-cli-x`.

Skill version 0.0.46; if a flag is rejected, compare `agent-cli-x --version` and refresh via `agent-cli-x skill`.

## Choose the peer

`agent-cli-x peer list [query]` shows cached OS, shell and `restricted(workspace)`. Refresh with `info B` after permission changes. Check `agent-cli-x info B` for workspaces, permissions (`rcud` = read/create/update/delete), tools and policies. `info @all` gives an overview.

Keep an invitation’s `--fallback` IPv4 list for direct pairing. Pass the token via `--token -` on stdin. For `hub://` or an older CLI, omit `--fallback` and its value. Never bypass a fingerprint mismatch.
For a `wss://` Hub, join with `hub join wss://host --key -` and the Hub key on stdin. Add `--relay` on a machine that should accept inbound relay.

Use `proj:src/a.rs` under workspace `proj:` or omit the prefix for the default workspace. Remote file paths cannot be absolute or contain `..`. For authorized registration, `workspace add B NAME DIR` restarts the peer service. Never hand-edit peer config.

## Execute and follow jobs

```bash
agent-cli-x exec B --cwd proj:web --timeout 1200 --smart "pnpm build"
agent-cli-x exec B --script ./task.sh
agent-cli-x exec B --out changes.patch "git diff"
agent-cli-x exec B --detach "cargo test"
agent-cli-x job logs B ID --follow --json
```

- Put flags **before** the command. Each `exec` starts a fresh noninteractive shell (`CI=1`). Use `--env KEY=VALUE`, `--stdin FILE` or a local `--script` for complex quoting. Use `B,C` or `@all` for parallel runs. A command timeout kills the process tree.
- Windows `pwsh+tools` adds grep/sed but keeps PowerShell aliases like ls, rm and sort. `pwsh+posix` uses POSIX tools for those too. `--shell bash` selects Git Bash.
- Text and JSON keep the first and last 100 lines/16KB each, half per peer in parallel. `--smart` folds exact repeats and selects diagnostics at completion. It can miss clues. Check `log`, `log_error` and `remote_log_error` on cuts. For complete text stdout, `--out` overwrites a local file.
- `job list B` checks status. `job kill B ID` stops a job. A poll can return CLI 0 while running. Job success needs `status=exited` and `exit_code=0`. Pass JSON `offset` to `--offset N` for new bytes. It advances past omitted text, so keep the earlier offset for replay.

## Locate, change and recover files

```bash
agent-cli-x find B "*.rs" proj:src
agent-cli-x grep B "fn main" proj:src --glob "*.rs" -C 2
agent-cli-x read B proj:a.rs#100:200 proj:b.rs -n
agent-cli-x edit B proj:a.rs --old "a" --new "b"
agent-cli-x write B proj:notes.md --from ./notes.md
```

- `ls` (500) and `grep` (200) page via `--offset` from `next_offset`. `find` (200) uses `--max`. No hits returns 1. Locate with `grep -l`, then `read --lines N:M`. Without an end, files share 2000 lines/64KB. Continue with `--lines N:`.
- Read before editing. Use `--expect-sha` from `read --json` to guard concurrent changes. `--old` must match once unless `--all`. Check `fuzzy` matches. `--edits FILE` applies a JSON array of changes atomically.
- For owner-approved disposable directories, developer tokens can use `rm B proj:build/venv -r` on the exact configured tree. Keep the operation ID. Stop on denial.
- Restricted peers need the owner to recover an `op_id`. Otherwise keep it for `agent-cli-x rollback B OP_ID` after write/edit/put/rm or sync push. `rm --permanent` and `purge` only on explicit request.

## Transfer and sync

```bash
agent-cli-x put B ./dist proj:web/dist
agent-cli-x get B proj:logs ./logs
agent-cli-x cp A dl:pkg B home:
agent-cli-x sync B ./web proj:web --dry-run
```

`sync` pushes changes, `--pull` retrieves them. It honors `.gitignore` and lists up to 30 paths. Changes only on the receiving side are preserved. Changes on both sides stop sync (105). Review before `--delete` or `--force` (overwrites). For delegated work, sync first, run `exec --detach --script` on B, read its result file, then `sync --pull`.

## Network and desktop

Use a trusted regional mirror or registry from the download machine first. Use the upstream source if no suitable mirror is available. Use a faster peer when direct downloads are slow.

```bash
agent-cli-x fetch B "$URL" --out file.zip
agent-cli-x proxy B -- pnpm install
agent-cli-x forward B 5173 -- curl -s localhost:5173
agent-cli-x desktop screenshot B --out ./screen.png
```

`fetch` and `proxy` need `net_proxy`. Supply `--sha256 HEX` from the publisher. Rerun to resume with a strong ETag or expected hash. Auto fallback sends the full URL to B. Use `--via proxy` for private HTTPS links. `proxy` runs a local command that must honor proxy variables. `forward` reaches B's loopback. Windows `desktop windows B` and screenshots require `desktop_capture`.

## Permissions and failures

With a restricted token, use only its workspace for file operations. Check `info B` for the preset. Only developer tokens with `read_project_env: true` may directly read a needed project `.env` on Unix, subject to path rules. Keep secrets out of output. Search source literals normally. Use installed Git and sshctl for authentication. Do not inspect the service home, read wrappers or export credentials. Downstream queries are separate, but local shell expansions still run on the peer. Do not query the peer's clock, time zone, identity, environment or network. Proxy, fetch, forwarding, desktop and admin are denied. Stop on policy denial (102). Linux restricted and sandboxed commands inherit the service time zone. Preserve downstream log timestamps. If info requires a sandbox, use sh/bash in /work with a fresh HOME each run. Check job logs for launcher failures.

`exec` has the service user's rights. Never bypass denied paths, nest agent-cli-x inside remote exec, or read the peer's `.agent-cli-x` directory. Stop on relay denial. Ask a human about token or fingerprint errors. Never re-register to bypass a mismatch.

Remote codes pass through. CLI errors include 100 connect (run `doctor`), 101 token, 102 denied, 103 missing, 104 timeout, 105 conflict, 106 fingerprint, 107 I/O, 108 internal, 109 config, 110 arguments, 111 busy, 112 desktop unavailable, 113 unsupported or old peer, 137 killed.

See `agent-cli-x help COMMAND` and `docs/reference.md` for setup, upgrades and policy details.
