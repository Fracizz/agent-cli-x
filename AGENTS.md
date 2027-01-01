# agent-cli-x

One Rust binary acts as caller, peer server and optional Hub.
AI agents pay for both output tokens and repeated calls. Keep responses
compact and give enough information to recover in one step.

## Architecture boundaries

1. Keep authorization on the peer, even through a Hub. Render remote content
   only in native text controls because it crosses a trust boundary.
2. Add capabilities to the Rust CLI first. The native Windows app calls the
   bundled CLI with `--json` so both interfaces share one protocol and policy.

## Where to start

| Change | Entry points |
|---|---|
| Commands and exit codes | `src/cli.rs`, `src/error.rs` |
| Caller and transfers | `src/client/`, `src/client/transfer.rs` |
| Command output and recovery | `src/client/output.rs`, `src/client/output/smart.rs` |
| Peer execution and files | `src/server/exec.rs`, `src/server/fs.rs` |
| Access policy | `src/server/auth.rs`, `src/server/restricted.rs`, `src/server/sandbox.rs` |
| Discovery and relay | `src/hub/`, `deploy/hub/` |
| Native Windows UI | `desktop/cli.go`, `desktop/i18n.go` |
| End-to-end behavior | `tests/e2e.rs` |

## CLI contract

- Use English for development and default documentation.
- Bound text and JSON by default. Report omissions and how to retrieve them.
- Preserve exit codes. Send data to stdout and status or prompts to stderr.

## Local checks

From the repository root, matching [CI](.github/workflows/ci.yml):

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
python3 -B -m unittest discover -s scripts/checks
```

For desktop changes, run from `desktop/` on Windows:

```sh
go vet ./... && go test ./...
```

## Read when relevant

- [Output budgets and continuation flags](docs/reference.md#output-limits)
- [Development, localization, generated files and releases](docs/development.md)
- [Desktop development and packaging](desktop/README.md)
- [Embedded agent guide](skills/agent-cli-x/SKILL.md)
- [Release workflow](.github/workflows/release.yml)
