# agent-cli-x Development Conventions

The primary users of agent-cli-x are AI agents. Every line it outputs enters the model context and is billed by token.
**Saving AI tokens is the core design principle of this project.** Follow these rules when changing commands, output, prompts, or skill documentation.

## Language and internationalization

Use English as the default language for development in this international project.

- Write identifiers, comments, docstrings, tests, examples, and commit messages in English.
- Use English for CLI help, prompts, diagnostics, and default documentation.
- Keep translations in the appropriate locale files and update them alongside the English text. Follow the desktop localization rules below for UI strings.
- For downloads and dependency installs, prefer a trusted mirror in the download machine's region. Use the upstream source when no suitable mirror is available. Keep examples independent of any particular region, mirror provider, or private peer.
- Keep shared instructions in `AGENTS.md`. `CLAUDE.md` imports this file via `@AGENTS.md`.

## Output must be bounded

- Any output that can grow with data volume must have a default limit and be constrained by both **line count and byte count**; individual lines must also be truncated (currently 2000 characters).
- When truncated, you must: state how much was omitted and how to get the rest (next `--lines` range, `--max`, local full log path). Do not make the AI guess and retry.
- `--json` and normal output use **the same limits**; only an explicit `--full` / explicit range parameter can lift them.
- Current defaults (think through token cost before changing, and update the “Output limits” section of `docs/reference.md`, the “Output limits” section of `docs/reference.zh-CN.md`, and SKILL.md):

  | Output | Default limit | Code location |
  |---|---|---|
  | `exec` / `job logs` | first and last 100 lines each, 16KB each | `src/client/output.rs` `SINGLE` |
  | each peer for multi-peer `exec` | first and last 50 lines each, 8KB each | `src/client/output.rs` `PER_PEER` |
  | `read` (no end line given) | 2000 lines / 64KB, 2000 characters per line | `src/cli.rs` `READ_WINDOW_*` |
  | `ls` | 500 entries / 60KB entry JSON (`--max` / `--offset`) | `src/cli.rs` / `src/server/fs.rs` |
  | `find` | 200 entries (`--max`), sorted by modification time descending | `src/server/fs.rs` |
  | `grep` | 200 matching entries or files / 60KB entry JSON (including context), 300 characters per line (`--max` / `--offset`) | `src/server/fs.rs` |
  | `sync` change list / conflicts | 30 each (total count given in full) | `src/client/transfer.rs` `SYNC_LIST` |
  | `sync` files left unchanged / files with no permission | 10 filenames each (total count also given) | `src/client/transfer.rs` `SYNC_AHEAD_LIST` |

- `desktop windows` defaults to 50 entries / 32KB entry JSON and a 200-character title (`--max` / `--offset` / `--full`); `desktop screenshot` defaults to a longest side of 1600 pixels / 1MB PNG, and `--full` still limits it to 64M pixels / 32MB.

- Reuse `client::output::HeadTail` / `clip_text` uniformly for truncation logic; do not implement separate versions.

## Reduce call rounds

An extra round trip requires resending the entire context, which is often more expensive than a few more lines of output.

- Exit codes must be stable and semantically clear (see the exit code table in SKILL.md), so AI can determine the next step without reading error text.
- Errors and prompts should directly give the executable next command (e.g. `Continue with --lines 2001:4000`, `Run agent-cli-x peer add first`).
- Cache what can be cached (e.g. `peer list` caches OS/shell); do not split something that can be done in one call into multiple calls (multi-peer parallel, direct `cp` transfer, `exec --script`).

## Output must be compact

- Normal output must not include decorative content (banners, emoji, repeated headings, verbose success messages). On success, ideally use one line; on failure, give the reason plus the next step.
- Status and prompts go to stderr, and data goes to stdout, so AI and scripts can process them separately.
- `--json` should contain only necessary fields without duplicating content (the same text should not appear both in `stdout` and another field).

## Skill documentation (`skills/agent-cli-x/SKILL.md`)

- Length should be determined by actual task needs; do not set a fixed token count or file size target. When trimming, prioritize removing duplicate content and retain key information that affects command selection, operational safety, and failure recovery.
- Write only the commands, rules, and safety constraints that AI needs frequently; put low-frequency content (auto-start on boot, upgrade details, configuration option descriptions) in `docs/reference.md` (README only provides an introduction and getting started), and point to it with one sentence in SKILL.md.
- When adding a feature, first ask: if AI did not know about it, would it make a mistake or take extra rounds? If not, do not put it in SKILL.md.
- SKILL.md is compiled into the binary via `include_str!` (`agent-cli-x skill`); rebuild after modifying it.

## Tests

- When changing output limits or truncation logic, update the unit tests in `src/client/output.rs` and `output_limits_save_context` in `tests/e2e.rs` accordingly.
- Before committing: `cargo fmt --check`, `cargo clippy --all-targets`, `cargo test`.

## Desktop version (`desktop/`)

- Native rendering via MyGo `ui.View`; the artifact is a single portable exe, with no installer. All business logic calls the CLI's `--json`; do not reimplement the protocol in Go; if a capability is missing, add it to the CLI first.
- Content returned from the remote side is displayed only through native text controls and must not be used as local operations or executable code.
- Use `T` or `errf` for UI strings. The existing translation table uses Chinese lookup keys and English values in `desktop/i18n.go`. `TestTranslationsComplete` fails when translations are missing, placeholders are inconsistent, or the dictionary has extra entries.
- After changes, run `go vet ./... && go test ./...` in `desktop/`; package with `desktop/scripts/build.ps1`.

## Release

- When changing the version number, synchronize `metadata.version` and the body `Skill version` in `skills/agent-cli-x/SKILL.md` (validated by unit test `skill_version_matches_package`), as well as `version` in `desktop/mygo.json` (validated by `TestVersionMatchesCLI` in `desktop`).
- Every version must have a corresponding `## <version>` entry in both `CHANGELOG.md` (English) and `CHANGELOG.zh-CN.md` (Chinese), with matching content.
- The release workflow uses `.github/scripts/release_notes.py` to combine Chinese and English release notes; if either language is missing, it fails before the build. Locally, you can preview by first running `python .github/scripts/release_notes.py v<version>`.
