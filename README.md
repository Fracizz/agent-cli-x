<div align="center">

# agent-cli-x · AI Remote Assistant

**Build on Linux, package on Windows and troubleshoot a test server from one Claude Code or Codex session.**<br>
Works on Windows, Linux and macOS. Connect directly or use a self-hosted hub for end-to-end encrypted access across networks.

[![Release](https://img.shields.io/github/v/release/Fracizz/agent-cli-x?label=release&color=111111)](https://github.com/Fracizz/agent-cli-x/releases/latest) [![CI](https://github.com/Fracizz/agent-cli-x/actions/workflows/ci.yml/badge.svg?branch=master)](https://github.com/Fracizz/agent-cli-x/actions/workflows/ci.yml) [![License](https://img.shields.io/badge/license-MIT-111111)](LICENSE) ![Windows](https://img.shields.io/badge/Windows-x64-0078D4) ![Linux](https://img.shields.io/badge/Linux-x64%20%7C%20ARM64-FCC624)

**[Download](https://github.com/Fracizz/agent-cli-x/releases/latest)** &nbsp;·&nbsp; **[Quick start](#quick-start)** &nbsp;·&nbsp; **[Self-hosted hub](docs/reference.md#self-hosted-hub)** &nbsp;·&nbsp; **[Full reference](docs/reference.md)** &nbsp;·&nbsp; **[Agent Skill](skills/agent-cli-x/SKILL.md)** &nbsp;·&nbsp; **[Changelog](CHANGELOG.md)** &nbsp;·&nbsp; **English** · [简体中文](README.zh-CN.md)

<br>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/img/architecture-en-dark.svg">
  <img src="docs/img/architecture-en-light.svg" width="900" alt="Claude Code, Codex or any shell on your machine calls agent-cli-x, which sends commands over pinned TLS to your other machines and returns trimmed output with the exit code.">
</picture>

</div>

<br>

## What can your AI assistant do remotely?

Open a project on your laptop and ask your agent to sync it to `build-01`, run the tests and explain any failures. Once the machines are paired, the agent uses agent-cli-x to run commands, inspect logs and edit files on the remote machine. Results come back to the same session.

- **Keep output manageable.** A command that prints 5,000 lines returns at most the first and last 100 by default. The agent can read more from the full log saved locally.
- **Work across platforms.** All three systems use the same commands and `workspace:path` syntax. Send a multiline script with `exec --script`.
- **Undo file changes.** Writes, edits, uploads and deletions return an operation ID you can use with `rollback`.

**Before granting access**, remember that `exec` runs with the full rights of the user who started `serve`. Use it on machines you manage and issue tokens only to trusted callers.

## See it work

A test fails on `build-01`. The agent finds the code, fixes it and runs the test again:

```console
$ agent-cli-x exec build-01 --cwd proj: "python test_pager.py"
Traceback (most recent call last):
  ...
AssertionError: got 10 pages, want 11

$ agent-cli-x grep build-01 "def page_count" proj: -A 2
proj:src/pager.py:1:def page_count(total, size):
proj:src/pager.py-2-    """Number of pages needed to show `total` items."""
proj:src/pager.py-3-    return total // size

$ agent-cli-x edit build-01 proj:src/pager.py --old "return total // size" --new "return -(-total // size)"
edited proj:src/pager.py, 1 replacements, starting at line 3
  op_id=20261216-121657-296966 (undo: agent-cli-x rollback <peer> 20261216-121657-296966)

$ agent-cli-x exec build-01 --cwd proj: "python test_pager.py"
2 checks passed
```

## Quick start

These steps assume the machines can connect directly. If they cannot, follow the [self-hosted hub guide](docs/reference.md#self-hosted-hub) for pairing in step 3.

**1 · Install** on both machines: the one your agent runs on and the one it should reach.

Prefer a trusted release mirror in the download machine's region. For the Linux and macOS commands below, set `ACX_RELEASES_URL` to the mirror's release base URL without a trailing slash. It must serve the GitHub-style `/latest` redirect and `/download/<tag>/<file>` paths. With no mirror configured, the examples use GitHub Releases.

Linux (x64 or ARM64, static binary):

```bash
R=${ACX_RELEASES_URL:-https://github.com/Fracizz/agent-cli-x/releases}
V=$(curl -fsSI "$R/latest" | tr -d '\r' | sed -n 's#^[Ll]ocation: .*/tag/##p')
mkdir -p ~/.local/bin
curl -fsSL "$R/download/$V/agent-cli-x-$V-$(uname -m)-linux-musl.tar.gz" | tar xz -C ~/.local/bin
```

macOS (Apple silicon or Intel):

```bash
R=${ACX_RELEASES_URL:-https://github.com/Fracizz/agent-cli-x/releases}
V=$(curl -fsSI "$R/latest" | tr -d '\r' | sed -n 's#^[Ll]ocation: .*/tag/##p')
mkdir -p ~/.local/bin
curl -fsSL "$R/download/$V/agent-cli-x-$V-$(uname -m | sed 's/arm64/aarch64/')-macos.tar.gz" | tar xz -C ~/.local/bin
```

Windows (x64): download the zip for the same version from your mirror or from [GitHub Releases](https://github.com/Fracizz/agent-cli-x/releases/latest), then put `agent-cli-x.exe` in a folder on your `PATH`. For mirrors that serve individual assets, use the release page to find the matching filename for any platform.

<sub>Check mirrored files against the publisher's `.sha256` on the release page. With Rust 1.88 or newer you can also run `cargo install --git https://github.com/Fracizz/agent-cli-x` with your Cargo registry configuration. Later, `agent-cli-x self-update` updates this machine from GitHub.</sub>

**2 · Share a project.** On the machine that has the project, as the user who runs the builds:

```bash
agent-cli-x init --name build-01 --workspace proj=/home/me/proj
agent-cli-x serve                  # runs in the background
agent-cli-x token add my-laptop    # prints the pairing command
```

<sub>On Windows, use `--workspace proj=D:/code/proj`. Drive `C:` is read-only by default, so for a project there run `init` without `--workspace`, then `agent-cli-x workspace add proj C:/code/proj --allow rcud`. The default port is 47821; if `serve` reports a missing firewall rule, run `agent-cli-x firewall open`.</sub>

**3 · Pair.** Run the printed `agent-cli-x peer add …` command on your agent's machine, after comparing its fingerprint with `agent-cli-x fingerprint` on the host. Then try it:

```bash
agent-cli-x info build-01
agent-cli-x exec build-01 --cwd proj: "git status"
```

**4 · Tell your agent.** Install the [Skill](skills/agent-cli-x/SKILL.md), about 1k tokens, which is loaded only when needed. For Claude Code:

```bash
mkdir -p ~/.claude/skills/agent-cli-x
agent-cli-x skill > ~/.claude/skills/agent-cli-x/SKILL.md
```

Then ask in plain words: *"Run the tests on build-01 and fix what fails."* Any other agent can read the same guide with `agent-cli-x skill`.

## Features

### Run commands

```bash
agent-cli-x exec build-01 --cwd proj:web --timeout 1200 "pnpm build"
agent-cli-x exec build-01 --script ./release.sh          # a local script, no quoting problems
agent-cli-x exec build-01 --out fix.patch "git diff"     # complete stdout into a local file
agent-cli-x exec build-01 --detach "cargo test"          # background job: job logs / list / kill
agent-cli-x exec build-01,win-01 "git pull"              # several machines at once, or @all
```

The remote exit code passes through. Background jobs keep running when `serve` is restarted or upgraded (under systemd, with the unit from the reference).

### Work on files

| | |
| :-- | :-- |
| **Find** | `find` by name, `grep` by content with context lines; both honor limits and page through the rest |
| **Read** | `read` takes several files and line ranges in one call |
| **Change** | `edit` replaces text that must match once, or applies a batch all-or-nothing; `write` creates files |
| **Undo** | `rollback <peer> <op_id>` reverts a write, edit, upload, sync push or deletion; `rm` uses the recycle bin |
| **Transfer** | `put`, `get`, and `cp` directly between two peers |

### Sync a project both ways

```bash
agent-cli-x sync build-01 . proj: --dry-run    # show the plan
agent-cli-x sync build-01 . proj:              # send only new and changed files
agent-cli-x sync build-01 . proj: --pull       # bring the peer's changes back
```

`sync` honors `.gitignore` and remembers the last sync. A file changed only on the receiving side is left alone. If both sides changed the same file, it stops and changes nothing.

### Use the other machine's network

```bash
agent-cli-x forward build-01 5173 -- curl -s http://127.0.0.1:5173/   # its dev server, on your localhost
agent-cli-x proxy build-01 -- pnpm install                            # runs here, downloads through it
```

`forward` reaches only the peer's loopback ports. For downloads, try a regional mirror directly before using `proxy`. The peer's owner must enable `proxy`.

### At home on Windows

Agents tend to write POSIX commands. On a Windows peer, agent-cli-x detects WinuxCmd, coreutils, busybox, Git for Windows or MSYS2 and makes `grep`, `sed`, `head` and similar tools available to PowerShell. `--shell bash` uses Git Bash, not WSL. Idle PowerShell processes are kept ready, so a short command took about 170 ms instead of 520 ms in our local test.

With the owner's permission, `desktop screenshot` and `desktop windows` let an agent see the Windows desktop. They are read-only and off by default.

### Hand a task to another agent

If a peer has Codex, Claude Code or Gemini CLI installed, your agent can push the project, start the other agent in the background, then read its answer and review the diff. Only the brief, the answer and the diff enter your agent's context. See the [walkthrough](docs/reference.md#delegating-work-to-an-agent-on-a-peer).

### Look after the machines

`info @all` shows which peers are online and their versions, `doctor` checks this machine's setup, and `upgrade <peer> --latest` updates a peer remotely.

### Self-hosted hub and cross-network access

```bash
agent-cli-x hub serve     # on one machine with a fixed address
agent-cli-x hub invite    # prints the join command to run on the others
```

Join both machines to the same hub. Paired machines try direct connections first and look up changed addresses automatically. If they cannot reach each other, run `agent-cli-x hub relay on` on the destination to relay end-to-end encrypted traffic. Both machines need outbound access to the hub on TCP 47822. See [pairing and deployment](docs/reference.md#self-hosted-hub) for Docker Compose and systemd.

## Desktop app (Windows)

Prefer a window to a terminal? Download `agent-cli-x-desktop-*-x86_64-windows.exe` from your release mirror or [GitHub Releases](https://github.com/Fracizz/agent-cli-x/releases/latest) and run it: one portable file with the CLI built in, nothing to install. It pairs machines, shows which are online, follows background jobs, undoes file changes callers made here, and fixes start-at-boot and the firewall. The interface is available in English and Chinese. Building it: [desktop/README.md](desktop/README.md).

## Start at boot

Nobody can restart `serve` remotely once it is down, so set up autostart on every machine you share. The reference has ready-to-use [systemd and Task Scheduler setups](docs/reference.md#start-at-boot-recommended). Run `agent-cli-x doctor` afterwards to check them.

## Security and privacy

- **Connections** use TLS with a pinned certificate fingerprint. If the fingerprint changes, the call is refused.
- **Access** needs a token. Each caller can have its own, revocable at any time; `token add guest --code` issues one that expires after 4 hours. Pairing works in one direction only.
- **File commands** stay inside registered workspaces and follow per-path read, create, update and delete rules. `.env` files and private keys are denied by default.
- **`exec` is not covered by those file rules.** For hard isolation, run `serve` as a separate low-privilege user.
- **Every request** is written to an audit log on the machine being accessed.
- **Direct by default, no telemetry.** On its own, agent-cli-x only checks GitHub for a new release once a day; set `AGENT_CLI_X_NO_UPDATE_CHECK=1` to turn it off. If you join a machine to your own hub, it also reports its name, certificate fingerprint and addresses there.

Details are in the [security model](docs/reference.md#security-model).

## Documentation

| | |
| :-- | :-- |
| **[Commands](docs/reference.md#commands)** | Every command and option |
| **[Output limits](docs/reference.md#output-limits)** | Default budgets and how to get omitted data |
| **[Multiple machines](docs/reference.md#multiple-machines)** | Tokens, remote upgrades, port changes, hub discovery and relay, one-way access |
| **[Configuration](docs/reference.md#configuration)** | `config.toml`, path permissions, performance |
| **[Remote development on Windows](docs/reference.md#remote-development-on-windows)** | POSIX tools, bash, environment |
| **[Exit codes](docs/reference.md#exit-codes)** | What each code means |
| **[Agent Skill](skills/agent-cli-x/SKILL.md)** | The short guide agents read |

## Development

```bash
cargo build --locked --release
cargo fmt --check && cargo clippy --all-targets && cargo test
```

It is written in synchronous Rust with rustls: no async runtime and no OpenSSL. Conventions are in [AGENTS.md](AGENTS.md).

## License

[MIT](LICENSE)
