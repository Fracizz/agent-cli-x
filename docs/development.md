# Developing agent-cli-x

[AGENTS.md](../AGENTS.md) is the shared project map. [CLAUDE.md](../CLAUDE.md)
imports it. Gemini CLI also reads the map through its project settings.
Keep task-specific details here so the map stays short.

## Language and localization

Use English for identifiers, comments, docstrings, tests, examples, commit
messages, CLI help, prompts, diagnostics and default documentation. Update
translations with their source text. Prefer a trusted mirror in the download
machine's region, with upstream as the fallback. Keep examples independent
of private peers, regions and mirror providers.

For the Windows UI, use `T` or `errf` with Chinese lookup keys and English
values in [i18n.go](../desktop/i18n.go). `TestTranslationsComplete` checks
coverage, placeholders and unused entries. Render peer content as inert
text in native MyGo controls. Keep local actions under local user control.
See the [desktop guide](../desktop/README.md) for setup and manual checks.

## CLI and output changes

Start with the [output reference](reference.md#output-limits). The default
data budgets apply to both text and JSON. Use line and byte limits for
logs, a character cap per line, entry and payload budgets for pages, and
pixel and byte caps for screenshots. Explicit ranges and flags change the
applicable budget. Even full JSON command output has an in-memory cap.

- Reuse `HeadTail`, `clip_text` and the line helpers in
  [output.rs](../src/client/output.rs). File windows live in
  [cli.rs](../src/cli.rs), listing and search in [fs.rs](../src/server/fs.rs),
  and sync summaries in [transfer.rs](../src/client/transfer.rs).
- Report the omitted count and the exact next range, cursor, command or
  saved log path. Preserve a recovery path if a log write fails.
- Prefer one-line success messages and one copy of each JSON value.
  Pair errors with the next executable step. Keep [exit codes](../src/error.rs)
  stable so callers can choose that step programmatically.
- Combine operations where practical, such as multi-peer execution, direct
  copies and scripts. Reuse cached peer OS and shell information.
- For budget changes, update the English and [Chinese reference](reference.zh-CN.md#输出上限)
  together with the affected [agent guide](../skills/agent-cli-x/SKILL.md).
  Update the output unit tests and `output_limits_save_context` in
  [e2e.rs](../tests/e2e.rs). Run focused checks from the root:

```sh
cargo test --locked client::output
cargo test --locked --test e2e output_limits_save_context
```

## Embedded guide

Keep the README focused on getting started. Include frequent commands, safety
constraints and recovery advice in the agent guide when omitting them would
cause mistakes or extra calls. Size it by task needs and trim duplicate content
first. Link to the reference for startup, upgrades and configuration details.

The CLI embeds the guide via `include_str!`. Rebuild and inspect the result
from the repository root with `cargo run --locked -- skill`.

## Repository checks

Use the [root commands](../AGENTS.md#local-checks) before committing.
[CI](../.github/workflows/ci.yml) also checks all Rust targets on the minimum
toolchain declared in [Cargo.toml](../Cargo.toml). Run the desktop checks on
Windows for changes to the native UI. Record any platform-specific checks
that remain outstanding.

| Tracked file | Update through | Consistency check |
|---|---|---|
| `Cargo.lock` | Cargo after a manifest change, or `cargo update -p NAME` for a targeted update | Locked Rust builds and tests |
| `desktop/go.sum` | `go mod tidy` in `desktop/` | `go mod tidy -diff` |
| `desktop/resources/icon.png`, `tray.png` | Edit [genicon](../desktop/tools/genicon/main.go), then run `go run ./tools/genicon` in `desktop/` | CI regenerates both and compares the bytes |

### Local agent hooks

The [guard](../scripts/checks/agent_guard.py) uses Python 3.9+ and its standard
library. Run agents from a trusted checkout with `python3` on PATH (Codex on
Windows uses `python`). Review the script and launcher before trusting them.

| Client | Project config | Event |
|---|---|---|
| Codex | [hooks.json](../.codex/hooks.json) | `PreToolUse` for shell and patch calls. Review new or changed definitions in `/hooks`. |
| Claude Code | [settings.json](../.claude/settings.json) | `PreToolUse` for shell and file edits |
| Gemini CLI | [settings.json](../.gemini/settings.json) | `BeforeTool` for shell and file edits |

The hook checks common direct commands before execution. Use fast-forward
pushes or a new branch, keep Git verification enabled, and check ownership
before stopping one process by positive PID. Update generated files with
their tools. Denials suggest the next step. The guard reads tool input
without running the supplied command or storing its contents.

These checks depend on the client loading the project hook. They cannot
verify process ownership, interpret every shell expansion or inspect arbitrary
scripts. External terminals and remote peer policies are separate. CI checks
file consistency but cannot establish how a file was edited.

## Releases

Use the version from `Cargo.toml` for both `metadata.version` and the body
`Skill version` in the embedded guide and for `version` in
[mygo.json](../desktop/mygo.json). The Rust test `skill_version_matches_package`
and the Go test `TestVersionMatchesCLI` cover these relationships.

Add matching `## <version>` sections to the [English](../CHANGELOG.md) and
[Chinese](../CHANGELOG.zh-CN.md) changelogs. Review both for the same content.
The [release workflow](../.github/workflows/release.yml) checks for nonempty
entries before building a tag. Preview the current release from the root:

```sh
package=$(cargo pkgid --locked)
python3 .github/scripts/release_notes.py "v${package##*[@#]}"
```

For a single portable Windows executable with the matching CLI embedded,
run `powershell -File desktop/scripts/build.ps1` from the repository root.
