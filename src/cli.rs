//! 命令行入口。

use crate::client::{self, multi, output::ExecOutput, Client};
use crate::config::{self, Peer, TokenEntry, DEFAULT_TOKEN_NAME};
use crate::error::{AppError, Result};
use crate::{autostart, doctor, http, hub, server, tls, update, util, wsconfig};
use clap::{Parser, Subcommand};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{IsTerminal, Read};
use std::path::PathBuf;
use std::time::Duration;

const SKILL: &str = include_str!("../skills/agent-cli-x/SKILL.md");
const CALL_TIMEOUT: Duration = Duration::from_secs(120);
const DEFAULT_LISTEN: &str = "0.0.0.0:47821";
const MISSING_PEER_IP: &str = "peer-ip.invalid";
const PAIR_HINT: &str =
    "Use the peer's reachable IP or replace the entire address with hub:// if relay is enabled";

#[derive(Parser)]
#[command(
    name = "agent-cli-x",
    version,
    after_long_help = "\
Choose by task:
  Discover    peer list [query] shows OS and shell. info B shows workspaces and rights.
  Run         exec B [OPTIONS] COMMAND runs on B. Put flags before COMMAND.
  Long jobs   exec B --detach COMMAND returns an ID. job logs B ID --follow waits.
  Inspect     grep B PATTERN finds matches. read B PATH --lines N:M shows context.
  Move files  put uploads, get downloads, cp copies between peers. sync pushes by default.
  Network     fetch saves a URL locally. proxy runs a local command via B.
              forward exposes a peer loopback port locally.
  Recover     rollback B OP_ID undoes supported changes. purge removes recovery data.

Use --smart for noisy logs and exec --out FILE for full text stdout (overwrites FILE).
Use sync --dry-run before --delete or --force. Check doctor on connection failures.",
    help_template = "\
{usage-heading} {usage}

Common commands:
  Peers       peer  info  doctor
  Run         exec  job
  Files       ls  find  grep  read  edit  write  rm  rollback
  Transfer    sync  put  get  cp
  Network     fetch  proxy  forward

Administration:
  Setup       init  whoami  fingerprint  token  policy  workspace  hub
  Service     serve  stop  restart  autostart  firewall  set-port
  Maintain    upgrade  self-update  purge
  Other       desktop  skill  help

Options:
{options}

agent-cli-x help <COMMAND>    Show usage and options
agent-cli-x skill             Print the AI guide
Paths use workspace:relative/path, e.g. proj:src/main.rs.
Remote exit codes pass through. See docs/reference.md for CLI errors.{after-help}"
)]
pub struct Cli {
    /// Output as JSON
    #[arg(long, global = true)]
    json: bool,
    /// Config directory, same as AGENT_CLI_X_HOME (internal: scheduled tasks and UAC don't inherit the variable)
    #[arg(long, hide = true, value_name = "DIR")]
    home: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(clap::Args)]
struct LogArgs {
    /// Full output (single-peer JSON caps at 1MB, multi-peer at 8MB per peer)
    #[arg(long)]
    full: bool,
    /// Fold exact repeats and show diagnostics with context on completion
    #[arg(long, conflicts_with = "full")]
    smart: bool,
}

#[derive(clap::Args)]
struct PageArgs {
    /// Skip N rows. Use next_offset from the previous JSON response
    #[arg(long, default_value_t = 0, value_name = "N")]
    offset: usize,
    /// Remove byte and line clipping. The --max row limit still applies
    #[arg(long)]
    full: bool,
}

#[derive(Subcommand)]
enum Cmd {
    /// Initialize this machine: machine ID, token, self-signed cert, commented config.toml
    Init {
        /// Node name (default: hostname), shown in peers' info / peer list
        #[arg(long)]
        name: Option<String>,
        /// Listen address
        #[arg(long, default_value = DEFAULT_LISTEN)]
        listen: String,
        /// Workspace, repeatable: --workspace proj=D:/code/proj
        #[arg(long = "workspace", value_name = "NAME=PATH")]
        workspaces: Vec<String>,
        /// Dedicated Unix development container: default restricted tokens to developer and allow project .env reads
        #[arg(long)]
        development: bool,
        /// Overwrite existing config (replaces token, cert and machine ID; peers must re-run peer add)
        #[arg(long)]
        force: bool,
    },
    /// Run server in background by default (logs go to ~/.agent-cli-x/serve-logs/)
    Serve {
        /// Max seconds to wait if the port is in use (new process waits for old one on upgrade)
        #[arg(long, hide = true, default_value_t = 0)]
        wait_port: u64,
        /// Only validate config.toml and cert, don't start (use after manual edits)
        #[arg(long)]
        check: bool,
        /// Explicitly select background mode (the default)
        #[arg(long, conflicts_with_all = ["check", "foreground"])]
        background: bool,
        /// Stay in foreground for troubleshooting or service managers
        #[arg(long, conflicts_with = "check")]
        foreground: bool,
        /// Internal startup handshake for the detached server
        #[arg(long, hide = true, conflicts_with_all = ["background", "foreground", "check"])]
        background_child: bool,
    },
    /// Show this node's name, ID, fingerprint and workspaces (offline)
    Whoami {
        /// Also print the `peer add` command for other machines (includes default token)
        #[arg(long)]
        pair: bool,
    },
    /// Self-check: config, local service, autostart, firewall, peer connectivity and versions
    Doctor {
        /// Skip peer checks
        #[arg(long)]
        no_peers: bool,
    },
    /// This machine's inbound firewall rule (serve already adds it at startup when run as admin/root)
    #[command(subcommand)]
    Firewall(FirewallCmd),
    /// Start this machine's serve at boot (Windows scheduled task; elsewhere see docs/reference.md "Start at boot")
    #[command(subcommand)]
    Autostart(AutostartCmd),
    /// Manage tokens for access to this machine (issued per caller, individually revocable)
    #[command(subcommand)]
    Token(TokenCmd),
    /// Manage scoped, time-limited permissions on this machine (owner only)
    #[command(subcommand)]
    Policy(crate::policy::Command),
    /// Manage this machine's workspaces: edits config.toml safely and restarts the local serve
    #[command(subcommand)]
    Workspace(WorkspaceCmd),
    /// Upgrade peers remotely: upload new binary and restart (peer may be A,B or @all)
    Upgrade {
        peer: String,
        /// Binary to deploy, default: the running one (peer OS/arch must match)
        #[arg(long)]
        binary: Option<PathBuf>,
        /// Deploy the latest GitHub release for the peer's OS/arch (downloaded here, sha256-checked); skips peers already on it
        #[arg(long, conflicts_with = "binary")]
        latest: bool,
        /// Upgrade even if peer has running background jobs (jobs are interrupted)
        #[arg(long)]
        force: bool,
    },
    /// Update this machine's binary to the latest GitHub release (--check: only compare versions)
    SelfUpdate {
        /// Only report whether a newer version exists
        #[arg(long)]
        check: bool,
    },
    /// Refresh the new-version cache (started in the background once a day; do not run manually)
    #[command(hide = true)]
    UpdateCheck,
    /// Restart peer serve (binary unchanged; peer validates config first, refuses if invalid); peer may be A,B or @all
    Restart {
        peer: String,
        /// Restart even if peer has running background jobs (jobs are interrupted)
        #[arg(long)]
        force: bool,
    },
    /// Stop this machine's serve (local only; background jobs keep running; autostart starts it again at boot)
    Stop {
        /// Stop even if systemd would kill running background jobs with it
        #[arg(long)]
        force: bool,
    },
    /// Change peer listen port: switches only after the new port is confirmed reachable, else reverted; also updates the local peer address
    SetPort { peer: String, port: u16 },
    /// Print this machine's cert fingerprint (for verification in peer add)
    Fingerprint,
    /// Background job runner (started by serve, do not run manually)
    #[command(hide = true)]
    JobRun { dir: PathBuf },
    /// Print usage guide for AI
    Skill,
    /// Manage peers
    #[command(subcommand)]
    Peer(PeerCmd),
    /// Self-hosted address discovery and optional encrypted reverse relay
    #[command(subcommand)]
    Hub(HubCmd),
    /// Show peer info (name/ID, OS, shell, workspaces, deny list); A,B or @all shows an overview
    Info { peer: String },
    /// Observe a Windows desktop (requires policy.desktop_capture = true on peer)
    #[command(subcommand)]
    Desktop(DesktopCmd),
    /// Run on a peer, A,B or @all. Put options before the command
    Exec {
        peer: String,
        /// Working dir (workspace:relative/path), default: peer's default workspace root
        #[arg(long)]
        cwd: Option<String>,
        /// pwsh / powershell / cmd / sh / bash; default pwsh on Windows, sh on Linux
        #[arg(long)]
        shell: Option<String>,
        /// Timeout in seconds (capped by max_timeout_secs foreground, job_timeout_secs background)
        #[arg(long)]
        timeout: Option<u64>,
        /// Extra env var, repeatable: --env KEY=VALUE
        #[arg(long = "env", value_name = "KEY=VALUE")]
        envs: Vec<String>,
        /// Return a job ID immediately. Follow with job logs PEER ID --follow
        #[arg(long, conflicts_with = "smart")]
        detach: bool,
        #[command(flatten)]
        log: LogArgs,
        /// Run a local script instead of COMMAND (- reads stdin)
        #[arg(long, value_name = "FILE", conflicts_with = "command")]
        script: Option<PathBuf>,
        /// Feed a local file (`-` = this stdin) to the remote command's stdin (max 8MB; not with --detach)
        #[arg(long, value_name = "FILE", conflicts_with = "detach")]
        stdin: Option<PathBuf>,
        /// Overwrite a local file with full stdout. Stderr stays bounded
        #[arg(long, value_name = "FILE", conflicts_with_all = ["detach", "smart"])]
        out: Option<PathBuf>,
        /// Command to run (multiple args are joined by spaces)
        #[arg(
            required_unless_present = "script",
            trailing_var_arg = true,
            allow_hyphen_values = true
        )]
        command: Vec<String>,
    },
    /// Manage background jobs
    #[command(subcommand)]
    Job(JobCmd),
    /// Download an HTTP(S) file through a peer, resume interrupted downloads and verify SHA-256
    Fetch {
        peer: String,
        url: String,
        /// Local file to create. Existing files are preserved
        #[arg(long, value_name = "FILE")]
        out: PathBuf,
        /// Expected SHA-256 from the publisher (64 hex digits)
        #[arg(long)]
        sha256: Option<String>,
        /// Auto tries the proxy tunnel first, then lets the peer download and send the file
        #[arg(long, value_enum, default_value = "auto")]
        via: crate::fetch::Via,
        /// Additional attempts after transient failures
        #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u8).range(0..=8))]
        retries: u8,
    },
    /// Run a LOCAL command with its HTTP(S) traffic going out through a peer (peer needs policy.net_proxy = true)
    #[command(
        after_help = "Examples: agent-cli-x proxy B -- npm install   agent-cli-x proxy B -- curl -fLO https://host/file.zip
Only programs honoring HTTP_PROXY/HTTPS_PROXY use it (npm, pnpm, pip, uv, cargo, git over https, curl, Go); SSH and Java don't."
    )]
    Proxy {
        peer: String,
        /// Command to run here (after `--`)
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        command: Vec<String>,
    },
    /// Map TCP ports on a peer's loopback to 127.0.0.1 here (dev servers, debuggers, databases)
    #[command(
        after_help = "Examples: agent-cli-x forward B 5173 -- curl -s http://127.0.0.1:5173/   (forwarding lasts while the command runs)\n          agent-cli-x forward B 15432:5432 9229              (until stopped)\nPORT maps the same port; LOCAL:REMOTE picks another local port. Peer needs policy.port_forward (default on)."
    )]
    Forward {
        peer: String,
        /// PORT or LOCAL:REMOTE, one or more
        #[arg(required = true, value_name = "PORT")]
        ports: Vec<String>,
        /// Command to run here while forwarding (after `--`); without it, forward until stopped
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// Sync a local dir with a peer dir: only new/changed files (sha256); --pull brings the peer's changes back
    #[command(
        after_help = "Examples: agent-cli-x sync B ./web proj:web --delete      (push)\n          agent-cli-x sync B ./web proj:web --pull        (bring back what changed on B)\nRemembers the last sync: a file changed only on the other side is left alone (reported), one changed on both sides is a conflict (exit 105, nothing changed). --force ignores that record and makes the receiving side match the sending side.\nHonors local .gitignore (--no-ignore to include ignored files), skips .git and symlinks. --delete only touches files the peer's .gitignore doesn't ignore. Pushed changes undo with rollback <op_id>; pulled-over local files are backed up in ~/.agent-cli-x/sync-backup/."
    )]
    Sync {
        peer: String,
        /// Local directory
        local: PathBuf,
        /// Remote directory (workspace:relative/path); its contents mirror `local`
        dest: String,
        /// Files/dirs to exclude, repeatable
        #[arg(long)]
        exclude: Vec<String>,
        /// Delete files on the receiving side that the sending side doesn't have
        #[arg(long)]
        delete: bool,
        /// Only show what would change
        #[arg(long)]
        dry_run: bool,
        /// Include files ignored by .gitignore
        #[arg(long)]
        no_ignore: bool,
        /// Reverse direction: bring the peer's changes into the local dir
        #[arg(long)]
        pull: bool,
        /// Ignore the last-sync record: make the receiving side match the sending side (overwrites its changes)
        #[arg(long)]
        force: bool,
    },
    /// List a directory (honors .gitignore, hides denied paths)
    Ls {
        peer: String,
        path: Option<String>,
        #[arg(long, default_value_t = 1)]
        depth: usize,
        /// Max entries to list
        #[arg(long, default_value_t = 500, value_name = "N")]
        max: usize,
        #[command(flatten)]
        page: PageArgs,
    },
    /// Find files by name glob, newest first (honors .gitignore, hides denied paths)
    #[command(
        after_help = "Pattern is relative to the search dir; without `/` it matches at any depth.\nExamples: find B '*.rs' proj:src   find B 'src/**/test_*.py'   find B 'Cargo.toml'"
    )]
    Find {
        peer: String,
        /// Glob, e.g. "*.rs", "src/**/*.ts"
        pattern: String,
        /// Search dir (workspace:relative/path), default: default workspace root
        path: Option<String>,
        /// Max paths to return
        #[arg(long, default_value_t = 200, value_name = "N")]
        max: usize,
    },
    /// Search file contents on a peer (regex, honors .gitignore, skips binaries and denied paths)
    Grep {
        peer: String,
        pattern: String,
        /// Search scope (workspace:relative/path), default: default workspace root
        path: Option<String>,
        /// Only search matching files, repeatable: --glob "*.rs"
        #[arg(long)]
        glob: Vec<String>,
        /// Case-insensitive
        #[arg(short = 'i', long)]
        ignore_case: bool,
        /// Match literally (not regex)
        #[arg(short = 'F', long)]
        fixed: bool,
        /// Lines of context around each match (max 50)
        #[arg(short = 'C', long, value_name = "N")]
        context: Option<usize>,
        /// Lines of context after each match
        #[arg(short = 'A', long, value_name = "N")]
        after: Option<usize>,
        /// Lines of context before each match
        #[arg(short = 'B', long, value_name = "N")]
        before: Option<usize>,
        /// Only list files that contain a match
        #[arg(short = 'l', long, conflicts_with_all = ["count", "context", "after", "before"])]
        files: bool,
        /// Count matching lines per file
        #[arg(short = 'c', long, conflicts_with_all = ["context", "after", "before"])]
        count: bool,
        /// Max matching lines to return (files with -l / -c)
        #[arg(long, default_value_t = 200, value_name = "N")]
        max: usize,
        #[command(flatten)]
        page: PageArgs,
    },
    /// Read text files (several share one 2000-line / 64KB window); images are downloaded to a local temp path
    Read {
        peer: String,
        /// One or more paths; per-file range as `path#START:END` (e.g. proj:a.rs#100:200)
        #[arg(required = true)]
        paths: Vec<String>,
        /// Line range for every path, e.g. 100:200, 100:, :50. Without an end line, reads at most 2000 lines / 64KB
        #[arg(long)]
        lines: Option<String>,
        /// Prefix line numbers
        #[arg(short = 'n', long)]
        number: bool,
    },
    /// Write a whole file (content from --content / --from / stdin)
    Write {
        peer: String,
        path: String,
        #[arg(long, conflicts_with = "from")]
        content: Option<String>,
        /// Read content from a local file
        #[arg(long)]
        from: Option<PathBuf>,
        /// No-op: parent dirs are always created now (kept for compatibility)
        #[arg(long, hide = true)]
        mkdir: bool,
        /// Write only if the remote file's current sha256 equals this (optimistic lock)
        #[arg(long)]
        expect_sha: Option<String>,
    },
    /// Exact text replace in a file (old must match uniquely; falls back to ignoring trailing whitespace / smart quotes / dashes)
    #[command(
        after_help = "Several edits in one call (applied in order, all or nothing):\n  agent-cli-x edit B proj:a.rs --edits - <<'EOF'\n  [{\"old\": \"fn a()\", \"new\": \"fn b()\"}, {\"old\": \"x\", \"new\": \"y\", \"all\": true}]\n  EOF"
    )]
    Edit {
        peer: String,
        path: String,
        /// JSON array [{"old","new","all"?}] from a file or `-` (stdin); replaces --old/--new
        #[arg(long, value_name = "FILE", conflicts_with_all = ["old", "old_file", "new", "new_file", "all"])]
        edits: Option<PathBuf>,
        #[arg(long, conflicts_with = "old_file")]
        old: Option<String>,
        /// Read old text from a local file (avoids shell escaping)
        #[arg(long)]
        old_file: Option<PathBuf>,
        #[arg(long, conflicts_with = "new_file")]
        new: Option<String>,
        /// Read new text from a local file
        #[arg(long)]
        new_file: Option<PathBuf>,
        /// Replace all matches
        #[arg(long)]
        all: bool,
        #[arg(long)]
        expect_sha: Option<String>,
    },
    /// Upload a local file or dir to a peer (into the target if it is an existing dir, like cp -r)
    Put {
        peer: String,
        local: PathBuf,
        /// Remote target (workspace:relative/path)
        dest: String,
        /// Files/dirs to exclude, repeatable: --exclude node_modules --exclude "*.log"
        #[arg(long)]
        exclude: Vec<String>,
    },
    /// Download a file or dir from a peer (into the local target if it is an existing dir)
    Get {
        peer: String,
        /// Remote source (workspace:relative/path)
        src: String,
        local: PathBuf,
        #[arg(long)]
        exclude: Vec<String>,
    },
    /// Copy a file or dir directly between two peers (streamed via this machine, not saved to local disk)
    #[command(
        after_help = "Example: agent-cli-x cp win127 dl:pkg ub40 home:\nSame as put: into the target if it is an existing dir. Target needs 0.0.4+; older versions fall back to a local temp dir relay (deleted afterwards)."
    )]
    Cp {
        /// Source peer
        src_peer: String,
        /// Source path (workspace:relative/path)
        src: String,
        /// Target peer
        dst_peer: String,
        /// Target path (workspace:relative/path)
        dest: String,
        #[arg(long)]
        exclude: Vec<String>,
    },
    /// Delete a file or dir: moved to the peer's trash by default, restorable via rollback (needs path permission d)
    Rm {
        peer: String,
        path: String,
        /// Delete a dir and all its contents
        #[arg(short = 'r', long)]
        recursive: bool,
        /// Delete permanently: no trash, no backup, unrecoverable
        #[arg(long)]
        permanent: bool,
    },
    /// Undo one write / edit / put / rm (peer `@local`: a change a caller made on this machine)
    Rollback { peer: String, op_id: String },
    /// Permanently remove the trash entry and backups of an operation (frees space; no rollback afterwards)
    Purge { peer: String, op_id: String },
}

#[derive(Subcommand)]
enum DesktopCmd {
    /// List visible top-level windows with physical rectangles and DPI
    Windows {
        peer: String,
        #[arg(long, default_value_t = 50, value_name = "N")]
        max: usize,
        #[arg(long, default_value_t = 0)]
        offset: usize,
        /// Case-insensitive title substring
        #[arg(long, default_value = "")]
        title: String,
        /// Keep full titles and raise the page byte cap (--max still applies)
        #[arg(long)]
        full: bool,
    },
    /// Capture displayed pixels and save PNG on this machine (default: foreground window)
    Screenshot {
        peer: String,
        /// foreground or a window ID from desktop windows; does not activate the window
        #[arg(long, conflicts_with_all = ["screen", "region"])]
        window: Option<String>,
        /// Capture the entire virtual desktop
        #[arg(long, conflicts_with = "region")]
        screen: bool,
        /// Physical desktop coordinates X,Y,W,H (negative X/Y allowed)
        #[arg(long, allow_hyphen_values = true)]
        region: Option<String>,
        /// Preview's longest edge (1..8192); may shrink further to fit 1MB
        #[arg(long, default_value_t = crate::desktop::PREVIEW_EDGE)]
        max_edge: u32,
        /// Original pixels (hard cap 64M pixels / 32MB PNG)
        #[arg(long)]
        full: bool,
        /// Local PNG path; default ~/.agent-cli-x/screenshots/<unique>.png; never overwrites
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum PeerCmd {
    /// Register a peer. Without --fingerprint it only shows the fingerprint for verification
    Add {
        name: String,
        /// IP:port (default port 47821), or hub:// for relay-only pairing with --fingerprint
        addr: String,
        /// `-` reads it from stdin, keeping it out of the process list
        #[arg(long)]
        token: String,
        /// Up to three comma-separated backup IPv4 addresses on the same port (requires fingerprint)
        #[arg(long, value_name = "IP,...")]
        fallback: Option<String>,
        /// Peer fingerprint (get via `agent-cli-x fingerprint` on the peer)
        #[arg(long)]
        fingerprint: Option<String>,
        /// Local remark: one line, at most 300 characters; empty clears it
        #[arg(long)]
        remark: Option<String>,
    },
    /// Change address/token (verified before saving), or a local remark (works offline)
    Set {
        name: String,
        /// New address IP:port or hub://
        #[arg(long, required_unless_present_any = ["token", "remark"])]
        addr: Option<String>,
        #[arg(long)]
        token: Option<String>,
        /// Local remark: one line, at most 300 characters; empty clears it
        #[arg(long)]
        remark: Option<String>,
    },
    /// List registered peers; optional fuzzy filter (case-insensitive substring of
    /// name / node name / IP:port / OS / remark; several terms must all match). Exit 1 = none
    List {
        /// e.g. `prod`, `10.0.0`, `windows`, `linux 192.168`
        query: Vec<String>,
    },
    /// Remove a peer
    Remove { name: String },
}

#[derive(Subcommand)]
enum HubCmd {
    /// Run the hub in the foreground (for a service manager); creates its certificate and join key on first start
    Serve {
        #[arg(long, default_value_t = format!("0.0.0.0:{}", hub::DEFAULT_PORT))]
        listen: String,
    },
    /// Print the join command for other machines (contains the join key): for the hub on this machine, else for the hub it joined
    Invite {
        /// Public DNS name or IP to put in the join command (on the hub host)
        #[arg(long)]
        host: Option<String>,
        /// Externally reachable hub port
        #[arg(long, default_value_t = hub::DEFAULT_PORT)]
        port: u16,
    },
    /// Use a hub: this machine's serve reports its address there, and unreachable peers are looked up there
    Join {
        /// IP[:port] (default port 47822) or wss://host[:port]
        addr: String,
        /// `-` reads it from stdin, keeping it out of the process list
        #[arg(long)]
        key: String,
        /// Native Hub fingerprint; wss:// verifies the HTTPS certificate for the hostname
        #[arg(long)]
        fingerprint: Option<String>,
        /// Report this address instead of the detected ones (port mapping / NAT), repeatable
        #[arg(long, value_name = "HOST[:PORT]")]
        advertise: Vec<String>,
        /// Allow inbound calls through the hub, even when serve listens on loopback
        #[arg(long)]
        relay: bool,
    },
    /// Allow or stop new inbound calls through the hub, including on a loopback-only serve
    Relay {
        #[arg(value_parser = ["on", "off"])]
        mode: String,
    },
    /// Show hub reachability, reported addresses and inbound relay state
    Status,
    /// Stop using the hub
    Leave,
}

#[derive(Subcommand)]
enum WorkspaceCmd {
    /// Add or update a workspace: `workspace add B data D:/ --default` on peer B, or omit the peer for this machine
    Add {
        /// [PEER] NAME DIR (DIR is a path on that machine)
        #[arg(num_args = 2..=3, required = true, value_name = "ARG")]
        args: Vec<String>,
        /// Also make it the default workspace (used for paths without `<workspace>:`)
        #[arg(long)]
        default: bool,
        /// Also write a [[policy.paths]] rule `<name>:` with these permissions, e.g. rcud (overrides read-only presets such as C:/)
        #[arg(long)]
        allow: Option<String>,
        /// Restart even if systemd would kill running background jobs with serve
        #[arg(long)]
        force: bool,
    },
    /// Remove a workspace with its default setting and `<name>:` rules: `workspace remove [PEER] NAME`
    Remove {
        /// [PEER] NAME
        #[arg(num_args = 1..=2, required = true, value_name = "ARG")]
        args: Vec<String>,
        /// Restart even if systemd would kill running background jobs with serve
        #[arg(long)]
        force: bool,
    },
}

#[derive(Subcommand)]
enum FirewallCmd {
    /// Show whether other machines can reach the listen port
    Status {
        /// Port to check, default: listen port in config.toml
        #[arg(long)]
        port: Option<u16>,
    },
    /// Allow inbound connections, once (Windows: per-program rule, asks UAC; Linux: ufw/firewalld port, needs root)
    Open {
        /// Port to open, default: listen port in config.toml
        #[arg(long)]
        port: Option<u16>,
        /// Ask UAC even without an interactive terminal (someone must be at the screen)
        #[arg(long)]
        uac: bool,
        /// Already running elevated (internal, after UAC)
        #[arg(long, hide = true)]
        elevated: bool,
    },
    /// Remove the rules agent-cli-x added
    Close {
        /// Already running elevated (internal, after UAC)
        #[arg(long, hide = true)]
        elevated: bool,
    },
}

#[derive(Subcommand)]
enum AutostartCmd {
    /// Show whether serve starts at boot
    Status {
        /// The hub on this machine (`hub serve`) instead of serve
        #[arg(long)]
        hub: bool,
    },
    /// Register (or repair) the boot task for the current user, once; asks UAC. With --hub, also starts the hub now
    Enable {
        /// The hub on this machine (`hub serve`) instead of serve
        #[arg(long)]
        hub: bool,
        /// Also allow inbound connections, with the same UAC prompt
        #[arg(long)]
        firewall: bool,
        /// Ask UAC even without an interactive terminal (someone must be at the screen)
        #[arg(long)]
        uac: bool,
        /// Already running elevated, for this user (internal, after UAC)
        #[arg(long, hide = true, value_name = "SID")]
        elevated: Option<String>,
    },
    /// Remove the boot task (a running serve keeps running; with --hub, the hub stops)
    Disable {
        /// The hub on this machine (`hub serve`) instead of serve
        #[arg(long)]
        hub: bool,
        /// Ask UAC even without an interactive terminal (someone must be at the screen)
        #[arg(long)]
        uac: bool,
        /// Already running elevated (internal, after UAC)
        #[arg(long, hide = true)]
        elevated: bool,
    },
}

#[derive(clap::Args)]
struct RestrictionArgs {
    /// Use the workspace default restricted profile (strict unless configured)
    #[arg(long, conflicts_with = "profile")]
    restricted: bool,
    /// Require a Linux sandbox from [policy.sandboxes.WORKSPACE] (implies restricted)
    #[arg(long, requires = "workspace", conflicts_with_all = ["restricted", "profile"])]
    sandbox: bool,
    /// Select a built-in restricted preset instead of the workspace default
    #[arg(long, value_enum, conflicts_with_all = ["sandbox", "profile"])]
    preset: Option<config::RestrictionPreset>,
    /// Project for --restricted, --preset or --sandbox (required for --sandbox)
    #[arg(long, conflicts_with = "profile")]
    workspace: Option<String>,
    /// Issue a restricted token from [policy.profiles.NAME]
    #[arg(long)]
    profile: Option<String>,
}

fn profile_path(cfg: &config::Config, p: &config::RestrictedProfile) -> Option<String> {
    if cfg.workspaces.is_empty() && p.workspace == server::workspace::AUTO_WORKSPACE {
        config::user_home().map(|dir| dir.display().to_string())
    } else {
        cfg.workspaces.get(&p.workspace).cloned()
    }
}

fn profile_summary(cfg: &config::Config, p: &config::RestrictedProfile) -> String {
    let path = profile_path(cfg, p).unwrap_or_else(|| "unavailable".into());
    format!(
        "restricted({}) {} preset={} read_project_env={} upload={} download={} ({})",
        p.workspace,
        path.replace(['\r', '\n'], " "),
        p.preset.name(),
        p.read_project_env,
        p.upload,
        p.download,
        if p.sandbox {
            "Linux sandbox required"
        } else {
            "commands are not sandboxed"
        }
    )
}

fn relay_note(no_relay: bool) -> &'static str {
    if no_relay {
        ", no-relay"
    } else {
        ", relay allowed: exec can reach this machine's saved peers"
    }
}

impl RestrictionArgs {
    fn resolve(
        &self,
        cfg: &config::Config,
        home: &std::path::Path,
    ) -> Result<Option<config::RestrictedProfile>> {
        if !self.restricted && !self.sandbox && self.profile.is_none() && self.preset.is_none() {
            if self.workspace.is_some() {
                return Err(AppError::bad_request(
                    "--workspace requires --restricted, --preset or --sandbox",
                ));
            }
            return Ok(None);
        }
        let ws = server::workspace::Workspaces::new(cfg, home)?;
        let profile = if let Some(name) = &self.profile {
            cfg.policy
                .profiles
                .get(name)
                .ok_or_else(|| AppError::bad_request(format!("unknown restricted profile {name}")))?
                .snapshot()?
        } else {
            let workspace = self
                .workspace
                .as_deref()
                .or(ws.default_name())
                .ok_or_else(|| AppError::bad_request("choose --restricted --workspace NAME"))?;
            if self.sandbox {
                config::RestrictionPreset::Sandbox.builtin(workspace)
            } else if let Some(preset) = self.preset {
                preset.builtin(workspace)
            } else if let Some(spec) = cfg
                .policy
                .profiles
                .values()
                .find(|p| p.default && p.workspace == workspace)
            {
                spec.snapshot()?
            } else {
                config::RestrictionPreset::Strict.builtin(workspace)
            }
        };
        if profile.preset == config::RestrictionPreset::Developer && ws.is_auto() {
            return Err(AppError::bad_request(
                "developer requires an explicit project workspace",
            ));
        }
        if !ws.list().any(|(n, _)| n == &profile.workspace) {
            return Err(AppError::bad_request(format!(
                "unknown workspace {}",
                profile.workspace
            )));
        }
        if cfg.policy.require_sandbox && !profile.sandbox {
            return Err(AppError::denied(
                "this peer requires --sandbox and an isolated workspace",
            ));
        }
        if profile.sandbox {
            server::sandbox::check(cfg, &ws, home, &profile.workspace)?;
        }
        Ok(Some(profile))
    }
}

#[derive(Subcommand)]
enum TokenCmd {
    /// Issue a named token (90 days by default) and print the caller's pairing command
    Add {
        name: String,
        /// No relay: this caller's exec on this machine can't use agent-cli-x to reach other nodes or manage credentials (default for restricted tokens)
        #[arg(long)]
        no_relay: bool,
        /// Let a restricted caller's exec reach other nodes with this machine's saved credentials
        #[arg(long, conflicts_with = "no_relay")]
        allow_relay: bool,
        #[command(flatten)]
        access: RestrictionArgs,
        /// Authorization code: temporary token that expires after --ttl (default 4h)
        #[arg(long)]
        code: bool,
        /// Authorization code lifetime: 4h by default, up to 90d (s/m/h/d)
        #[arg(long, requires = "code", value_parser = crate::policy::duration)]
        ttl: Option<u64>,
    },
    /// Change restrictions of an issued token (token unchanged)
    Set {
        name: String,
        /// No relay (also set when first restricting a token)
        #[arg(long, required_unless_present_any = ["allow_relay", "restricted", "sandbox", "profile", "preset", "unrestricted"])]
        no_relay: bool,
        /// Allow relay again
        #[arg(long, conflicts_with = "no_relay")]
        allow_relay: bool,
        #[command(flatten)]
        access: RestrictionArgs,
        /// Remove the restricted profile without changing the relay flag
        #[arg(long, conflicts_with_all = ["restricted", "profile", "sandbox", "preset"])]
        unrestricted: bool,
    },
    /// List issued tokens (name, creation time, restrictions)
    List,
    /// Revoke a caller's token (takes effect within seconds on a running serve)
    Remove { name: String },
    /// Rotate a token (name `default` rotates the default token in config.toml); an authorization code is renewed for --ttl
    Rotate {
        name: String,
        /// Authorization code lifetime after renewal: 4h by default, up to 90d (s/m/h/d)
        #[arg(long, value_parser = crate::policy::duration)]
        ttl: Option<u64>,
    },
}

#[derive(Subcommand)]
enum JobCmd {
    /// List recent background jobs
    List {
        peer: String,
        /// Maximum number of jobs to show
        #[arg(
            long = "max",
            visible_alias = "limit",
            default_value_t = 20,
            value_name = "N"
        )]
        limit: usize,
    },
    /// Read job output. Success requires JSON status=exited and exit_code=0
    Logs {
        peer: String,
        id: String,
        /// Wait for completion and return the job exit code
        #[arg(short = 'f', long)]
        follow: bool,
        #[command(flatten)]
        log: LogArgs,
        /// Resume at the byte offset returned by a previous job logs call
        #[arg(long, default_value_t = 0, value_name = "BYTES")]
        offset: u64,
    },
    /// Kill a job (whole process tree)
    Kill { peer: String, id: String },
}

/// 在“禁止借道”的 exec 环境里，只放行不联网、不涉及凭据的本地命令。
fn parse_desktop_region(text: &str) -> Result<crate::desktop::Rect> {
    let values = text
        .split(',')
        .map(|s| s.trim().parse::<i64>())
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|_| {
            AppError::bad_request("--region must be physical desktop X,Y,W,H, e.g. -1920,0,800,600")
        })?;
    let bad =
        || AppError::bad_request("--region needs X,Y,W,H with i32 X/Y and positive width/height");
    if values.len() != 4 {
        return Err(bad());
    }
    crate::desktop::Rect {
        x: values[0].try_into().map_err(|_| bad())?,
        y: values[1].try_into().map_err(|_| bad())?,
        width: values[2].try_into().map_err(|_| bad())?,
        height: values[3].try_into().map_err(|_| bad())?,
    }
    .validate()
}

fn desktop_command(command: DesktopCmd, json_output: bool) -> Result<i32> {
    match command {
        DesktopCmd::Windows {
            peer,
            max,
            offset,
            title,
            full,
        } => {
            let req = crate::desktop::WindowsRequest {
                max,
                offset,
                title,
                full,
            };
            req.validate()?;
            let body = serde_json::to_value(&req).map_err(|e| AppError::internal(e.to_string()))?;
            let value = Client::load(&peer)?
                .call("/v1/desktop/windows", &body, CALL_TIMEOUT)
                .map_err(client::desktop::upgrade_hint)?;
            if json_output {
                println!("{value}");
            } else {
                for w in value["windows"].as_array().into_iter().flatten() {
                    let id = w["id"].as_str().unwrap_or("?");
                    let title = w["title"]
                        .as_str()
                        .unwrap_or("")
                        .replace(['\r', '\n', '\t'], " ");
                    let r = &w["rect"];
                    println!(
                        "{id} pid={} {}x{}{:+}{:+} dpi={}{}{} {title}",
                        w["pid"],
                        r["width"],
                        r["height"],
                        r["x"].as_i64().unwrap_or(0),
                        r["y"].as_i64().unwrap_or(0),
                        w["dpi"],
                        if w["foreground"] == true {
                            " foreground"
                        } else {
                            ""
                        },
                        if w["minimized"] == true {
                            " minimized"
                        } else {
                            ""
                        }
                    );
                }
                if let Some(next) = value["next_offset"].as_u64() {
                    eprintln!("{} windows omitted; continue with --offset {next} --max {max} (keep the same --title filter)",value["omitted"]);
                }
                let clipped = value["windows"].as_array().map_or(0, |rows| {
                    rows.iter()
                        .map(|v| v["title_omitted_chars"].as_u64().unwrap_or(0))
                        .sum::<u64>()
                });
                if clipped > 0 {
                    eprintln!(
                        "{clipped} title characters omitted; use --full for full window titles"
                    );
                }
            }
        }
        DesktopCmd::Screenshot {
            peer,
            window,
            screen,
            region,
            max_edge,
            full,
            out,
        } => {
            let region = region.as_deref().map(parse_desktop_region).transpose()?;
            let req = crate::desktop::CaptureRequest {
                window,
                screen,
                region,
                max_edge,
                full,
            };
            req.validate()?;
            let body = serde_json::to_value(req).map_err(|e| AppError::internal(e.to_string()))?;
            let value =
                client::desktop::screenshot(&Client::load(&peer)?, &body, out.as_deref(), full)?;
            if json_output {
                println!("{value}");
            } else {
                println!(
                    "{} ({}x{}, {} bytes; physical rect {},{},{},{})",
                    value["path"].as_str().unwrap_or(""),
                    value["width"],
                    value["height"],
                    value["bytes"],
                    value["rect"]["x"],
                    value["rect"]["y"],
                    value["rect"]["width"],
                    value["rect"]["height"]
                );
                if let Some(warning) = value["warning"].as_str() {
                    eprintln!("{warning}");
                }
            }
        }
    }
    Ok(0)
}

fn check_no_relay(cmd: &Cmd) -> Result<bool> {
    let Some(who) = std::env::var(config::NO_RELAY_ENV)
        .ok()
        .filter(|v| !v.is_empty())
    else {
        return Ok(false);
    };
    match cmd {
        Cmd::Skill | Cmd::Fingerprint | Cmd::Doctor { .. } | Cmd::Whoami { pair: false } => {
            Ok(true)
        }
        _ => Err(AppError::denied(format!(
            "Caller `{who}` is not allowed to relay. Stop here and ask the user for access from the original machine. Do not read credentials, clear {} or connect directly.",
            config::NO_RELAY_ENV
        ))),
    }
}

pub fn run() -> Result<i32> {
    let cli = Cli::parse();
    let json = cli.json;
    if let Some(home) = &cli.home {
        std::env::set_var("AGENT_CLI_X_HOME", home);
    }
    let no_relay = check_no_relay(&cli.cmd)?;
    // 被禁止借道的 exec 内不提醒也不联网；serve / 内部命令 / 升级命令本身不需要提醒
    if !no_relay
        && !matches!(
            cli.cmd,
            Cmd::Serve { .. }
                | Cmd::Hub(HubCmd::Serve { .. })
                | Cmd::JobRun { .. }
                | Cmd::Skill
                | Cmd::SelfUpdate { .. }
                | Cmd::UpdateCheck
        )
    {
        update::remind();
    }
    match cli.cmd {
        Cmd::Init {
            name,
            listen,
            workspaces,
            development,
            force,
        } => init(name, &listen, &workspaces, development, force, json),
        Cmd::JobRun { dir } => server::job_run(&dir),
        Cmd::Serve { check: true, .. } => {
            let listen = server::check(&config::home_dir())?;
            if json {
                println!("{}", json!({"ok": true, "listen": listen}));
            } else {
                println!("Config valid (listen {listen})");
            }
            Ok(0)
        }
        Cmd::Serve {
            wait_port,
            foreground: false,
            background_child: false,
            ..
        } => {
            let home = config::home_dir();
            let ready = server::background::start(&home, wait_port)?;
            if json {
                println!("{ready}");
            } else {
                eprintln!(
                    "Serving in background (pid {}); logs: {}",
                    ready["pid"],
                    server::log::dir(&home).display()
                );
                // 缺防火墙规则又没权限自动添加时，提示一次
                if let Some(hint) = ready["firewall_hint"].as_str() {
                    eprintln!("Firewall: {hint}");
                }
            }
            Ok(0)
        }
        Cmd::Serve {
            wait_port,
            background_child,
            ..
        } => server::serve(&config::home_dir(), wait_port, background_child).map(|_| 0),
        Cmd::Whoami { pair } => whoami(pair, json),
        // 禁止借道时不探测对端
        Cmd::Doctor { no_peers } => doctor::run(json, !no_peers && !no_relay),
        Cmd::Firewall(f) => firewall(f, json),
        Cmd::Autostart(a) => autostart_command(a, json),
        Cmd::Token(t) => token(t, json),
        Cmd::Policy(p) => crate::policy::run(p, json),
        Cmd::Workspace(w) => workspace(w, json),
        Cmd::Upgrade {
            peer,
            binary,
            latest,
            force,
        } => {
            client::disable_version_warning();
            each_peer(&peer, json, "upgrade", |c| {
                client::upgrade::upgrade(c, binary.as_deref(), latest, force)
            })
        }
        Cmd::SelfUpdate { check } => update::self_update(check, json),
        Cmd::UpdateCheck => update::refresh_cache(),
        Cmd::Restart { peer, force } => {
            each_peer(&peer, json, "restart", |c| client::admin::restart(c, force))
        }
        Cmd::Stop { force } => {
            let v = client::admin::stop(force)?;
            if json {
                println!("{v}");
            } else if v["pid"].is_null() {
                eprintln!("serve not running ({})", v["addr"].as_str().unwrap_or("?"));
            } else {
                let jobs = match (v["kept_jobs"].as_u64(), v["interrupted_jobs"].as_u64()) {
                    (Some(n), _) if n > 0 => format!("; {n} background jobs still running"),
                    (_, Some(n)) if n > 0 => format!("; {n} background jobs interrupted"),
                    _ => String::new(),
                };
                eprintln!("Stopped serve (pid {}){jobs}", v["pid"]);
            }
            Ok(0)
        }
        Cmd::SetPort { peer, port } => set_port(&peer, port, json),
        Cmd::Fingerprint => {
            let fp = tls::local_fingerprint(&config::home_dir())?;
            if json {
                println!("{}", json!({"fingerprint": fp}));
            } else {
                println!("{fp}");
            }
            Ok(0)
        }
        Cmd::Skill => {
            print!("{SKILL}");
            Ok(0)
        }
        Cmd::Peer(p) => peer(p, json),
        Cmd::Hub(h) => hub_command(h, json),
        Cmd::Info { peer } if multi::is_multi(&peer) => {
            Ok(multi::info_many(&multi::resolve(&peer)?, json))
        }
        Cmd::Info { peer } => {
            let v = Client::load(&peer)?.info(CALL_TIMEOUT)?;
            let _ = config::remember_peer_infos(&config::home_dir(), &[(peer.as_str(), &v)]);
            if json {
                println!("{v}");
            } else {
                print_info(&peer, &v);
            }
            Ok(0)
        }
        Cmd::Desktop(cmd) => desktop_command(cmd, json),
        Cmd::Fetch {
            peer,
            url,
            out,
            sha256,
            via,
            retries,
        } => crate::fetch::run(&Client::load(&peer)?, url, &out, sha256, via, retries, json),
        Cmd::Proxy { peer, command } => client::proxy::run(Client::load(&peer)?, &command, json),
        Cmd::Forward {
            peer,
            ports,
            command,
        } => client::forward::run(Client::load(&peer)?, &ports, &command, json),
        Cmd::Sync {
            peer,
            local,
            dest,
            exclude,
            delete,
            dry_run,
            no_ignore,
            pull,
            force,
        } => {
            let opts = client::transfer::SyncOpts {
                exclude: &exclude,
                delete,
                dry_run,
                no_ignore,
                pull,
                force,
            };
            let v = client::transfer::sync(&Client::load(&peer)?, &local, &dest, &opts)?;
            print_sync(&peer, &v, json);
            Ok(0)
        }
        Cmd::Exec {
            peer,
            cwd,
            shell,
            timeout,
            envs,
            detach,
            log: LogArgs { full, smart },
            script,
            stdin,
            out,
            command,
        } => {
            let dash = |p: &Option<PathBuf>| p.as_ref().is_some_and(|f| f.as_os_str() == "-");
            if dash(&script) && dash(&stdin) {
                return Err(AppError::bad_request(
                    "--script - and --stdin - both read this stdin; pass one of them as a file",
                ));
            }
            let cmd = match &script {
                Some(f) => script_text(f, shell.as_deref())?,
                None => command.join(" "),
            };
            let mut body = exec_body(cwd, shell, timeout, envs, cmd)?;
            if let Some(f) = &stdin {
                body["stdin_b64"] = json!(util::base64(&stdin_bytes(f)?));
            }
            if multi::is_multi(&peer) {
                if detach || out.is_some() {
                    return Err(AppError::bad_request(
                        "--detach and --out work with one peer only",
                    ));
                }
                let peers = multi::resolve(&peer)?;
                return Ok(multi::exec_many(&peers, &body, timeout, full, smart, json));
            }
            if detach {
                start_job(&peer, &body, json)
            } else {
                exec(&peer, &body, timeout, full, smart, json, out.as_deref())
            }
        }
        Cmd::Job(j) => job(j, json),
        Cmd::Ls {
            peer,
            path,
            depth,
            max,
            page: PageArgs { offset, full },
        } => {
            let v = Client::load(&peer)?.call(
                "/v1/fs/ls",
                &json!({"path": path.unwrap_or_default(), "depth": depth, "max": max, "offset": offset, "full": full}),
                CALL_TIMEOUT,
            )?;
            check_pagination_support(&v, offset, full, &peer)?;
            if json {
                println!("{v}");
            } else {
                for e in v["entries"].as_array().into_iter().flatten() {
                    let p = e["path"].as_str().unwrap_or_default();
                    match e["kind"].as_str() {
                        Some("d") => println!("{}/", p.escape_debug()),
                        Some("l") => println!("{}@", p.escape_debug()),
                        _ => println!(
                            "{}\t{}",
                            p.escape_debug(),
                            human_size(e["size"].as_u64().unwrap_or(0))
                        ),
                    }
                }
                print_page_hint(&v, max, "entries", &peer);
            }
            Ok(0)
        }
        Cmd::Find {
            peer,
            pattern,
            path,
            max,
        } => {
            let v = Client::load(&peer)?.call(
                "/v1/fs/find",
                &json!({"pattern": pattern, "path": path.unwrap_or_default(), "max": max}),
                CALL_TIMEOUT,
            )?;
            let paths = v["paths"].as_array().cloned().unwrap_or_default();
            if json {
                println!("{v}");
            } else {
                let ws = v["ws"].as_str().unwrap_or_default();
                for p in &paths {
                    println!("{ws}:{}", p.as_str().unwrap_or_default());
                }
                if v["truncated"].as_bool() == Some(true) {
                    let more = if v["total_capped"].as_bool() == Some(true) {
                        "+"
                    } else {
                        ""
                    };
                    eprintln!(
                        "[agent-cli-x: showing {} of {}{more} files (newest first); narrow the pattern/dir or raise --max]",
                        paths.len(),
                        v["total"]
                    );
                }
            }
            Ok(if paths.is_empty() { 1 } else { 0 })
        }
        Cmd::Grep {
            peer,
            pattern,
            path,
            glob,
            ignore_case,
            fixed,
            context,
            after,
            before,
            files,
            count,
            max,
            page: PageArgs { offset, full },
        } => {
            let mode = if files {
                "files"
            } else if count {
                "count"
            } else {
                "lines"
            };
            let before = before.or(context).unwrap_or(0);
            let after = after.or(context).unwrap_or(0);
            let v = Client::load(&peer)?.call(
                "/v1/fs/grep",
                &json!({
                    "pattern": pattern,
                    "path": path.unwrap_or_default(),
                    "glob": glob,
                    "ignore_case": ignore_case,
                    "fixed": fixed,
                    "max": max,
                    "offset": offset,
                    "full": full,
                    "mode": mode,
                    "before": before,
                    "after": after,
                }),
                CALL_TIMEOUT,
            )?;
            // 旧版对端会忽略新参数，返回结果里没有 mode：不能把它当成正确结果
            if v["mode"].is_null() && (mode != "lines" || before + after > 0) {
                return Err(unsupported_options(&peer, "-l/-c/-C/-A/-B"));
            }
            check_pagination_support(&v, offset, full, &peer)?;
            print_grep(&v, mode, before + after > 0, max, json, &peer);
            // 与 grep 一致：无匹配返回 1
            let n = v["count"]
                .as_u64()
                .unwrap_or_else(|| v["matches"].as_array().map_or(0, |a| a.len() as u64));
            Ok(if n == 0 { 1 } else { 0 })
        }
        Cmd::Read {
            peer,
            paths,
            lines,
            number,
        } => read(&peer, &paths, lines, number, json),
        Cmd::Write {
            peer,
            path,
            content,
            from,
            mkdir: _,
            expect_sha,
        } => {
            let content = match (content, from) {
                (Some(c), _) => c,
                (None, Some(f)) => read_local_text(&f)?,
                (None, None) => read_stdin()?,
            };
            let v = Client::load(&peer)?.call(
                "/v1/fs/write",
                // 新版服务端总是创建父目录；旧版服务端需要显式 mkdir
                &json!({"path": path, "content": content, "mkdir": true, "expect_sha": expect_sha}),
                CALL_TIMEOUT,
            )?;
            print_write_result(&v, json, "wrote");
            Ok(0)
        }
        Cmd::Edit {
            peer,
            path,
            edits,
            old,
            old_file,
            new,
            new_file,
            all,
            expect_sha,
        } => {
            let body = match edits {
                Some(f) => {
                    let list = parse_edits(&f)?;
                    json!({"path": path, "edits": list, "expect_sha": expect_sha})
                }
                None => {
                    let old = text_arg(old, old_file, "--old / --old-file (or --edits)")?;
                    let new = text_arg(new, new_file, "--new / --new-file")?;
                    json!({"path": path, "old": old, "new": new, "replace_all": all, "expect_sha": expect_sha})
                }
            };
            let v = Client::load(&peer)?
                .call("/v1/fs/edit", &body, CALL_TIMEOUT)
                .map_err(|mut e| {
                    // 旧版对端不认识 edits，只会报缺少 old 字段
                    if body.get("edits").is_some() && e.message.contains("missing field `old`") {
                        e.message = format!(
                            "peer does not support --edits (older version); run `agent-cli-x upgrade {peer}` or use --old/--new"
                        );
                    }
                    e
                })?;
            print_write_result(&v, json, "edited");
            if !json && v["fuzzy"] == true {
                eprintln!("[agent-cli-x: matched after ignoring trailing whitespace / smart quote / dash differences]");
            }
            Ok(0)
        }
        Cmd::Put {
            peer,
            local,
            dest,
            exclude,
        } => {
            let v = client::transfer::put(&Client::load(&peer)?, &local, &dest, &exclude)?;
            if json {
                println!("{v}");
            } else {
                println!(
                    "Uploaded {} files ({}) to {}",
                    v["files"],
                    human_size(v["bytes"].as_u64().unwrap_or(0)),
                    v["dest"].as_str().unwrap_or_default()
                );
                print_operation(&v, &peer, false);
                if v["skipped_symlinks"].as_u64().unwrap_or(0) > 0 {
                    eprintln!("[agent-cli-x: skipped {} symlinks]", v["skipped_symlinks"]);
                }
            }
            Ok(0)
        }
        Cmd::Get {
            peer,
            src,
            local,
            exclude,
        } => {
            let v = client::transfer::get(&Client::load(&peer)?, &src, &local, &exclude)?;
            if json {
                println!("{v}");
            } else {
                println!(
                    "Downloaded {} files ({}) to {}",
                    v["files"],
                    human_size(v["bytes"].as_u64().unwrap_or(0)),
                    v["dest"].as_str().unwrap_or_default()
                );
            }
            Ok(0)
        }
        Cmd::Cp {
            src_peer,
            src,
            dst_peer,
            dest,
            exclude,
        } => cp(&src_peer, &src, &dst_peer, &dest, &exclude, json),
        Cmd::Purge { peer, op_id } => {
            let v =
                Client::load(&peer)?.call("/v1/purge", &json!({"op_id": op_id}), CALL_TIMEOUT)?;
            if json {
                println!("{v}");
            } else {
                for f in v["files"].as_array().into_iter().flatten() {
                    let action = match f["action"].as_str() {
                        Some("purged") => "Permanently deleted from trash",
                        _ => "No longer in trash (may have been emptied or restored)",
                    };
                    println!("{action}: {}", f["path"].as_str().unwrap_or_default());
                }
                let n = v["backups"].as_u64().unwrap_or(0);
                if n > 0 {
                    println!(
                        "Deleted {n} backup copies ({})",
                        human_size(v["backup_bytes"].as_u64().unwrap_or(0))
                    );
                }
                println!("Operation {op_id} purged; rollback no longer possible");
            }
            Ok(0)
        }
        Cmd::Rm {
            peer,
            path,
            recursive,
            permanent,
        } => {
            let v = Client::load(&peer)?.call(
                "/v1/fs/rm",
                &json!({"path": path, "recursive": recursive, "permanent": permanent}),
                CALL_TIMEOUT,
            )?;
            if json {
                println!("{v}");
            } else {
                let mut parts = vec![format!(
                    "{} files ({})",
                    v["files"],
                    human_size(v["bytes"].as_u64().unwrap_or(0))
                )];
                if v["dirs"].as_u64().unwrap_or(0) > 0 {
                    parts.push(format!("{} dirs", v["dirs"]));
                }
                if v["links"].as_u64().unwrap_or(0) > 0 {
                    parts.push(format!("{} symlinks", v["links"]));
                }
                let how = match v["method"].as_str() {
                    Some("trash") => "Moved to trash",
                    Some("permanent") => "Permanently deleted",
                    _ => "Deleted (backed up)",
                };
                println!(
                    "{how} {}: {}",
                    v["path"].as_str().unwrap_or_default(),
                    parts.join(", ")
                );
                print_operation(&v, &peer, true);
                if let Some(e) = v["trash_error"].as_str() {
                    eprintln!(
                        "[agent-cli-x: trash unavailable ({e}); deleted after backup instead]"
                    );
                }
                if let Some(warning) = v["trash_warning"].as_str() {
                    eprintln!("[agent-cli-x: {warning}]");
                }
            }
            Ok(0)
        }
        Cmd::Rollback { peer, op_id } => {
            let client = if peer == "@local" {
                let home = config::home_dir();
                let cfg = config::load_config(&home)?;
                client::admin::local_client(&cfg, tls::local_fingerprint(&home)?)
            } else {
                Client::load(&peer)?
            };
            let v = client.call("/v1/rollback", &json!({"op_id": op_id}), CALL_TIMEOUT)?;
            if json {
                println!("{v}");
            } else {
                for f in v["files"].as_array().into_iter().flatten() {
                    let action = match f["action"].as_str() {
                        Some("deleted") => "Removed created file",
                        Some("rmdir") => "Removed created dir",
                        Some("kept_dir") => "Kept existing dir",
                        Some("recreated_dir") => "Recreated deleted dir",
                        Some("untrashed") => "Restored from trash",
                        Some("relinked") => "Recreated symlink",
                        Some("kept_link") => "Kept existing symlink",
                        Some("link_failed") => {
                            "Symlink recreation failed (possibly missing permission)"
                        }
                        _ => "Restored to pre-change content",
                    };
                    println!("{action}: {}", f["path"].as_str().unwrap_or_default());
                }
            }
            Ok(0)
        }
    }
}

/// `init` 生成的本机身份信息。
struct Initialized {
    node_name: String,
    node_id: String,
    token: String,
    fingerprint: String,
    workspaces: Vec<(String, String)>,
}

/// 生成 config.toml、证书与机器 ID（不检查是否已存在、不输出）。
fn init_files(
    name: Option<String>,
    listen: &str,
    workspaces: &[String],
    development: bool,
) -> Result<Initialized> {
    let home = config::home_dir();
    let cfg_path = config::config_path(&home);
    let node_name = name.unwrap_or_else(config::default_node_name);
    config::validate_name(&node_name, "machine")?;
    if development && (!cfg!(unix) || workspaces.len() != 1) {
        return Err(AppError::bad_request(
            "--development requires Unix and one explicit --workspace NAME=PATH",
        ));
    }
    let mut ws = Vec::new();
    for item in workspaces {
        let (name, path) = item.split_once('=').ok_or_else(|| {
            AppError::bad_request(format!("--workspace `{item}` must be NAME=PATH"))
        })?;
        config::validate_name(name, "workspace")?;
        let canon = dunce::canonicalize(path)
            .map_err(|e| AppError::bad_request(format!("Invalid workspace path `{path}`: {e}")))?;
        if development
            && (!canon.is_dir()
                || canon.parent().is_none()
                || canon.starts_with("/root")
                || config::user_home()
                    .and_then(|path| dunce::canonicalize(path).ok())
                    .is_some_and(|path| canon.starts_with(path)))
        {
            return Err(AppError::bad_request(
                "--development needs a dedicated project directory outside the service user's home",
            ));
        }
        ws.push((name.to_string(), canon.to_string_lossy().replace('\\', "/")));
    }
    std::fs::create_dir_all(&home)?;
    let token = util::random_hex(24);
    let node_id = util::short_id();
    let template = config::template(&node_name, &node_id, listen, &token, &ws, development);
    if development {
        config::parse_config(&template, &cfg_path)?;
    }
    let fp = tls::generate(&home)?;
    util::atomic_write(&cfg_path, template.as_bytes())?;
    util::restrict_permissions(&cfg_path);
    Ok(Initialized {
        node_name,
        node_id,
        token,
        fingerprint: fp,
        workspaces: ws,
    })
}

fn init(
    name: Option<String>,
    listen: &str,
    workspaces: &[String],
    development: bool,
    force: bool,
    json: bool,
) -> Result<i32> {
    let home = config::home_dir();
    let cfg_path = config::config_path(&home);
    if cfg_path.exists() && !force {
        return Err(AppError::config(format!(
            "{} already exists. To regenerate (replaces token, cert and machine ID) add --force",
            cfg_path.display()
        )));
    }
    let Initialized {
        node_name,
        node_id,
        token,
        fingerprint: fp,
        workspaces: ws,
    } = init_files(name, listen, workspaces, development)?;
    let port = listen.rsplit(':').next().unwrap_or("47821");
    if json {
        let ws_map: serde_json::Map<String, Value> =
            ws.iter().map(|(n, p)| (n.clone(), json!(p))).collect();
        println!(
            "{}",
            json!({
                "home": home.display().to_string(),
                "config": cfg_path.display().to_string(),
                "node_name": node_name,
                "node_id": node_id,
                "listen": listen,
                "token": token,
                "fingerprint": fp,
                "workspaces": ws_map,
            })
        );
        return Ok(0);
    }
    println!("Initialized {}", home.display());
    if development {
        println!("Restricted default: developer (project .env readable).");
    }
    println!("  Node:   {node_name} ({node_id})");
    println!("  Config: {}", cfg_path.display());
    println!("  Listen: {listen}");
    if !development {
        println!("  token:  {token}");
    }
    println!("  Fingerprint: {fp}");
    println!();
    println!("Next steps:");
    if development {
        println!(
            "  1. Review the project .env rule before sharing access or adding more workspaces."
        );
    } else if ws.is_empty() {
        println!("  1. Workspace: none given, so peers get your home dir as workspace `home`. More dirs: agent-cli-x workspace add <name> <dir> (callers can also run `workspace add <this-peer> ...`)");
    } else {
        println!("  1. Review the rules in the config (deny_paths / [[policy.paths]] / deny_commands); more dirs: agent-cli-x workspace add <name> <dir>");
    }
    println!("  2. Run `agent-cli-x serve`");
    if development {
        println!("  3. Run `agent-cli-x token add <name> --restricted` and share only its pairing command.");
    } else {
        println!("  3. On the machine that will access this one (per-caller token: `agent-cli-x token add <name>`):");
        let (cmd, others) = pair_command(&node_name, listen, &token, &fp);
        println!("     {cmd}");
        print_other_ips(&others);
    }
    println!("  4. Set up autostart (see README 'Start at boot'), then run `agent-cli-x doctor`");
    println!(
        "  Firewall: serve opens it itself when run as admin/root, otherwise prints this once: {}",
        crate::firewall::open_cmd(port.parse().unwrap_or(47821))
    );
    Ok(0)
}

/// 其他机器登记本机所需的 `peer add` 命令。监听全部网卡时挑选最可能被访问到的网卡地址
/// 备用 IPv4 附在命令末尾，沿用同一个端口和指纹，旧客户端可移除末尾参数。
fn pair_command(node_name: &str, listen: &str, token: &str, fp: &str) -> (String, Vec<String>) {
    let port = listen.rsplit(':').next().unwrap_or_default();
    let host = listen[..listen.len() - port.len()].trim_end_matches(':');
    let (ip, others) = match host {
        "" | "0.0.0.0" | "[::]" => {
            let (best, others) = crate::netif::peer_ips();
            let ip = best.unwrap_or_else(|| {
                eprintln!("No usable IPv4 address for pairing. {PAIR_HINT}");
                MISSING_PEER_IP.into()
            });
            (ip, others)
        }
        h => (h.to_string(), Vec::new()),
    };
    let cmd = format_pair_command(node_name, &format!("{ip}:{port}"), token, fp, &others);
    (cmd, others)
}

fn format_pair_command(name: &str, addr: &str, token: &str, fp: &str, others: &[String]) -> String {
    let mut cmd = format!("agent-cli-x peer add {name} {addr} --token {token} --fingerprint {fp}");
    if !others.is_empty() {
        cmd.push_str(" --fallback ");
        cmd.push_str(&others.join(","));
    }
    cmd
}

/// 普通输出：其他候选地址走 stderr，一行。
fn print_other_ips(others: &[String]) {
    if !others.is_empty() {
        eprintln!(
            "Other local IPs (replace the address if unreachable): {}",
            others.join(", ")
        );
    }
}

fn workspace(cmd: WorkspaceCmd, json: bool) -> Result<i32> {
    // 参数比必需的多一个时，第一个是对端名：由对端校验、改写自己的配置并重启
    let (peer, body) = match &cmd {
        WorkspaceCmd::Add {
            args,
            default,
            allow,
            force,
        } => {
            let (peer, name, dir) = match args.as_slice() {
                [p, n, d] => (Some(p), n, d),
                [n, d] => (None, n, d),
                _ => unreachable!("clap 限制 2..=3 个参数"),
            };
            let body = json!({"action": "add", "name": name, "path": dir,
                "default": default, "allow": allow, "force": force});
            (peer, body)
        }
        WorkspaceCmd::Remove { args, force } => {
            let (peer, name) = match args.as_slice() {
                [p, n] => (Some(p), n),
                [n] => (None, n),
                _ => unreachable!("clap 限制 1..=2 个参数"),
            };
            (
                peer,
                json!({"action": "remove", "name": name, "force": force}),
            )
        }
    };
    let s = |k: &str| body[k].as_str().unwrap_or_default();
    let v = match peer {
        Some(p) => client::admin::workspace(&Client::load(p)?, &body)?,
        None => {
            let home = config::home_dir();
            let planned = if s("action") == "add" {
                wsconfig::plan_add(
                    &home,
                    s("name"),
                    s("path"),
                    body["default"] == true,
                    body["allow"].as_str(),
                )?
            } else {
                wsconfig::plan_remove(&home, s("name"))?
            };
            wsconfig::apply_local(planned, body["force"] == true)?
        }
    };
    if json {
        println!("{v}");
        return Ok(0);
    }
    let who = peer.map_or(String::new(), |p| format!("{p}: "));
    let serve = if v["serve"] == "restarted" {
        "serve restarted"
    } else {
        "serve not running, start it with `agent-cli-x serve`"
    };
    let name = v["workspace"].as_str().unwrap_or_default();
    if s("action") == "add" {
        let path = v["path"].as_str().unwrap_or_default();
        eprintln!(
            "{who}workspace {name} = {path}{}; {serve}",
            if v["default"] == true {
                " (default)"
            } else {
                ""
            }
        );
        if let Some(m) = v["missing"].as_str().filter(|m| !m.is_empty()) {
            let target = peer.map_or(String::new(), |p| format!("{p} "));
            eprintln!(
                "note: preset path rules deny `{m}` in this workspace; to allow: agent-cli-x workspace add {target}{name} {path} --allow rcud"
            );
        }
    } else {
        eprintln!(
            "{who}removed workspace {name} ({} rules); {serve}",
            v["removed_rules"]
        );
    }
    Ok(0)
}

fn whoami(pair: bool, json: bool) -> Result<i32> {
    let home = config::home_dir();
    config::ensure_node_id(&home)?;
    let cfg = config::load_config(&home)?;
    let fp = tls::local_fingerprint(&home).unwrap_or_default();
    let pc = pair.then(|| pair_command(&cfg.node_name(), &cfg.listen, &cfg.token, &fp));
    let v = json!({
        "node_name": cfg.node_name(),
        "node_id": cfg.node_id,
        "hostname": crate::platform::hostname(),
        "os": std::env::consts::OS,
        "listen": cfg.listen,
        "fingerprint": fp,
        "workspaces": cfg.workspaces,
        "version": http::VERSION,
        "pair_command": pc.as_ref().map(|p| &p.0),
        "other_ips": pc.as_ref().map(|p| &p.1).filter(|o| !o.is_empty()),
    });
    if json {
        println!("{v}");
    } else {
        println!(
            "{} ({})  {}/{}",
            cfg.node_name(),
            cfg.node_id.as_deref().unwrap_or("-"),
            std::env::consts::OS,
            std::env::consts::ARCH
        );
        println!("  Listen: {}", cfg.listen);
        println!("  Fingerprint: {fp}");
        for (n, p) in &cfg.workspaces {
            println!("  Workspace {n} = {p}");
        }
        if let Some((cmd, others)) = &pc {
            println!("  On the machine that will access this one:");
            println!("    {cmd}");
            print_other_ips(others);
        }
    }
    Ok(0)
}

fn need_admin(what: &str, manual: String) -> AppError {
    AppError::new(
        "elevation_required",
        format!("{what} needs admin/root rights. Run: {manual}"),
    )
}

/// 弹 UAC，以管理员身份用 `args` 重跑本程序；`shown` 是提示用户手动执行的命令。
/// 被 AI 等非交互调用时不弹，避免卡住；`uac` 表示调用方确认屏幕前有人（桌面版）。
#[cfg(windows)]
fn elevate(args: &str, shown: &str, what: &str, uac: bool) -> Result<()> {
    let manual = format!("`agent-cli-x {shown}` in an admin PowerShell");
    if !uac && !std::io::stdin().is_terminal() {
        return Err(need_admin(what, manual));
    }
    eprintln!("Requesting administrator rights (UAC)...");
    let args = format!("{}{args}", config::home_flag());
    match crate::firewall::run_elevated(&args) {
        Ok(0) => Ok(()),
        Ok(code) => Err(AppError::io(format!(
            "elevated `agent-cli-x {shown}` failed (exit {code}). Run {manual}"
        ))),
        Err(1223) => Err(need_admin(
            what,
            "it again and accept the UAC prompt".into(),
        )),
        Err(e) => Err(AppError::io(format!(
            "cannot request admin rights (error {e}). Run {manual}"
        ))),
    }
}

fn service_of(hub: bool) -> autostart::Service {
    if hub {
        autostart::Service::Hub
    } else {
        autostart::Service::Serve
    }
}

/// `autostart status|enable|disable`：本机 serve 的开机自启。
fn autostart_command(cmd: AutostartCmd, json: bool) -> Result<i32> {
    if let AutostartCmd::Status { hub } = cmd {
        let st = autostart::state(service_of(hub));
        let problems = match &st {
            autostart::State::Registered(p) => p.as_slice(),
            _ => &[],
        };
        if json {
            let mut v = json!({"autostart": st.name()});
            if !problems.is_empty() {
                v["problems"] = json!(problems);
            }
            println!("{v}");
        } else if problems.is_empty() {
            println!("{}", st.name());
        } else {
            println!("{}: {}", st.name(), problems.join("; "));
        }
        return Ok(0);
    }
    #[cfg(not(windows))]
    return Err(AppError::new(
        "unsupported",
        "autostart enable/disable only manages the Windows scheduled task; see `Start at boot` in docs/reference.md",
    ));
    #[cfg(windows)]
    autostart_change(cmd, json)
}

#[cfg(windows)]
fn autostart_change(cmd: AutostartCmd, json: bool) -> Result<i32> {
    use crate::firewall as fw;
    let admin = crate::platform::is_elevated();
    let (service, inner, done) = match cmd {
        AutostartCmd::Status { .. } => unreachable!("上层已处理"),
        AutostartCmd::Enable {
            hub,
            firewall,
            uac,
            elevated,
        } => {
            let service = service_of(hub);
            let inner = elevated.is_some();
            let user = match elevated {
                Some(sid) => sid,
                None => autostart::current_user()?,
            };
            if admin {
                autostart::register(service, &user)?;
                let home = config::home_dir();
                // 规则按程序放行，端口只用于判断现状；UAC 换了账号时读不到原用户的配置
                let port = config::load_config(&home)
                    .ok()
                    .filter(|_| !hub)
                    .and_then(|c| c.listen.rsplit(':').next()?.parse().ok())
                    .unwrap_or(if hub { hub::DEFAULT_PORT } else { 47821 });
                if firewall && !fw::check(port).allowed() && !fw::add(&home, port) {
                    return Err(AppError::io(format!(
                        "autostart registered, but adding the firewall rule failed. Run {}",
                        fw::manual_cmd(port)
                    )));
                }
                if hub && !autostart::start(service) {
                    return Err(AppError::io(
                        "the hub's boot task is registered but could not be started",
                    ));
                }
            } else if inner {
                return Err(AppError::io("still not elevated after UAC"));
            } else {
                let shown = format!(
                    "autostart enable{}{}",
                    if hub { " --hub" } else { "" },
                    if firewall { " --firewall" } else { "" }
                );
                elevate(
                    &format!("{shown} --elevated {user}"),
                    &shown,
                    "Registering autostart",
                    uac,
                )?;
            }
            let done = if hub {
                "Hub started; it also starts at boot. Join command for other machines: agent-cli-x hub invite"
            } else {
                "Autostart enabled: serve starts at boot. To start it now: agent-cli-x serve"
            };
            (service, inner, done)
        }
        AutostartCmd::Disable { hub, uac, elevated } => {
            let service = service_of(hub);
            if matches!(autostart::state(service), autostart::State::Missing) {
                // 没有任务可删
            } else if admin {
                if hub {
                    autostart::stop(service);
                }
                if !autostart::unregister(service) {
                    return Err(AppError::io("cannot delete the scheduled task"));
                }
            } else if elevated {
                return Err(AppError::io("still not elevated after UAC"));
            } else {
                let shown = if hub {
                    "autostart disable --hub"
                } else {
                    "autostart disable"
                };
                elevate(
                    &format!("{shown} --elevated"),
                    shown,
                    "Removing autostart",
                    uac,
                )?;
            }
            let done = if hub {
                "Hub stopped and its autostart removed; its records are kept"
            } else {
                "Autostart disabled"
            };
            (service, elevated, done)
        }
    };
    if json {
        println!("{}", json!({"autostart": autostart::state(service).name()}));
    } else if !inner {
        eprintln!("{done}");
    }
    Ok(0)
}

/// `firewall status|open|close`：本机入站防火墙规则。serve 启动时已自动检查一次，
/// 这里给没有管理员 / root 权限启动 serve 的用户手动放行（Windows 交互终端下弹 UAC）。
fn firewall(cmd: FirewallCmd, json: bool) -> Result<i32> {
    use crate::firewall as fw;
    let home = config::home_dir();
    let port_of = |p: Option<u16>| -> Result<u16> {
        if let Some(p) = p {
            return Ok(p);
        }
        let cfg = config::load_config(&home)?;
        cfg.listen
            .rsplit(':')
            .next()
            .and_then(|p| p.parse().ok())
            .ok_or_else(|| {
                AppError::config(format!("invalid listen `{}` in config.toml", cfg.listen))
            })
    };
    match cmd {
        FirewallCmd::Status { port } => {
            let port = port_of(port)?;
            let st = fw::check(port);
            let fix = st.needs_action().then(|| fw::open_cmd(port));
            if json {
                let mut v = json!({"firewall": st.name(), "port": port});
                if let Some(f) = &fix {
                    v["fix"] = json!(f);
                }
                println!("{v}");
            } else {
                let line = match st {
                    fw::Status::Program | fw::Status::Added => {
                        format!("allowed: rule {} allows the program", fw::RULE)
                    }
                    fw::Status::Port => format!("allowed: inbound TCP {port}"),
                    fw::Status::NotChecked => format!(
                        "no host firewall to configure; cloud security groups must still allow TCP {port}"
                    ),
                    fw::Status::Unknown => "cannot query the firewall".into(),
                    fw::Status::Off => format!(
                        "Windows firewall is off; to keep working once it is turned on: {}",
                        fw::open_cmd(port)
                    ),
                    s => format!("{}. Run once: {}", fw::describe(s, port), fw::open_cmd(port)),
                };
                println!("{line}");
            }
            Ok(0)
        }
        FirewallCmd::Open {
            port,
            uac,
            elevated,
        } => {
            // Windows 按程序放行，不依赖端口；还没 init 时也能用
            let port = if cfg!(windows) {
                port_of(port).unwrap_or(47821)
            } else {
                port_of(port)?
            };
            let before = fw::check(port);
            let changed = if before.allowed() || before == fw::Status::NotChecked {
                false
            } else if crate::platform::is_elevated() {
                if !fw::add(&home, port) {
                    return Err(AppError::io(format!(
                        "adding the firewall rule failed ({}). Run {}",
                        fw::describe(before, port),
                        fw::manual_cmd(port)
                    )));
                }
                true
            } else if elevated {
                return Err(AppError::io("still not elevated after UAC"));
            } else {
                #[cfg(windows)]
                elevate(
                    &format!("firewall open --port {port} --elevated"),
                    "firewall open",
                    "Opening the firewall",
                    uac,
                )?;
                #[cfg(not(windows))]
                let _ = uac;
                #[cfg(not(windows))]
                return Err(need_admin("Opening the firewall", fw::open_cmd(port)));
                #[cfg(windows)]
                true
            };
            let after = if changed { fw::check(port) } else { before };
            if json {
                println!(
                    "{}",
                    json!({"firewall": after.name(), "port": port, "changed": changed})
                );
            } else if !elevated {
                eprintln!(
                    "{}",
                    match (changed, after) {
                        (_, fw::Status::NotChecked) => format!(
                            "No host firewall to configure; cloud security groups must still allow TCP {port}"
                        ),
                        (false, _) => format!("Already allowed (TCP {port})"),
                        (true, _) if cfg!(windows) => format!(
                            "Added inbound rule {} for this program (any port; stays valid across restarts, set-port and upgrades)",
                            fw::RULE
                        ),
                        (true, _) => format!("Allowed TCP {port}"),
                    }
                );
            }
            Ok(0)
        }
        FirewallCmd::Close { elevated } => {
            if !crate::platform::is_elevated() {
                if elevated {
                    return Err(AppError::io("still not elevated after UAC"));
                }
                #[cfg(windows)]
                {
                    elevate(
                        "firewall close --elevated",
                        "firewall close",
                        "Removing the firewall rule",
                        false,
                    )?;
                    if json {
                        println!("{}", json!({"removed": [format!("rule {}", fw::RULE)]}));
                    } else {
                        eprintln!("Removed inbound rule {}", fw::RULE);
                    }
                    return Ok(0);
                }
                #[cfg(not(windows))]
                return Err(need_admin(
                    "Removing firewall rules",
                    format!(
                        "sudo {} firewall close",
                        std::env::current_exe()
                            .map(|p| p.display().to_string())
                            .unwrap_or_else(|_| "agent-cli-x".into())
                    ),
                ));
            }
            let removed = fw::remove_all(&home);
            if json {
                println!("{}", json!({"removed": removed}));
            } else if !elevated {
                if removed.is_empty() {
                    eprintln!("Nothing to remove");
                } else {
                    eprintln!("Removed: {}", removed.join(", "));
                }
            }
            Ok(0)
        }
    }
}

fn token(cmd: TokenCmd, json: bool) -> Result<i32> {
    let home = config::home_dir();
    // 一次性授权场景（如 `token add guest --code`）：本机尚未 init 时用默认值自动初始化
    let auto_init = matches!(cmd, TokenCmd::Add { .. }) && !config::config_path(&home).exists();
    if auto_init {
        let i = init_files(None, DEFAULT_LISTEN, &[], false)?;
        if !json {
            eprintln!(
                "Not initialized yet; ran `agent-cli-x init` with defaults: {} (node {}, listen {DEFAULT_LISTEN}, workspace `home` = home dir)",
                home.display(),
                i.node_name
            );
        }
    }
    let cfg = config::load_config(&home)?;
    let fp = tls::local_fingerprint(&home)?;
    let _lock = crate::policy::writer(&home)?;
    let mut tokens = config::load_tokens(&home)?;
    let issued = |name: &str,
                  tok: &str,
                  verb: &str,
                  expires: Option<u64>,
                  no_relay: bool,
                  restricted: Option<&config::RestrictedProfile>| {
        let alias = if restricted.is_some() {
            format!("restricted-{}", util::random_hex(4))
        } else {
            cfg.node_name()
        };
        let (cmd, others) = pair_command(&alias, &cfg.listen, tok, &fp);
        let exp = expires.map(util::unix_iso);
        // 签发的令牌要等本机 serve 运行后调用端才能用
        let serving = client::admin::local_serve_running(&cfg);
        if json {
            let mut v = json!({"name": name, "token": tok, "pair_command": cmd});
            if let Some(profile) = restricted {
                v["restricted"] = json!(profile);
                v["no_relay"] = json!(no_relay);
                // Local owner preview only. The pairing command carries no path.
                v["workspace_path"] = json!(profile_path(&cfg, profile));
            }
            if !others.is_empty() {
                v["other_ips"] = json!(others);
            }
            if let Some(e) = &exp {
                v["expires"] = json!(e);
            }
            if auto_init {
                v["initialized"] = json!(true);
            }
            if !serving {
                v["serve"] = json!("not_running");
            }
            println!("{v}");
        } else {
            let rights = if let Some(p) = restricted {
                eprintln!("{}{}", profile_summary(&cfg, p), relay_note(no_relay));
                "restricted"
            } else {
                "full access"
            };
            match &exp {
                Some(e) => {
                    println!("{verb} authorization code `{name}` ({rights}, expires {e}; serve then stops unless a permanent token exists): {tok}")
                }
                None => println!("{verb} token `{name}`: {tok}"),
            }
            println!("Run on the caller (token shown only once):");
            println!("  {cmd}");
            print_other_ips(&others);
            if !serving {
                eprintln!("serve is not running here; start it before the caller pairs: agent-cli-x serve");
            }
        }
    };
    let code_expiry = |seconds: Option<u64>| util::unix_now() + seconds.unwrap_or(4 * 3600);
    match cmd {
        TokenCmd::Add {
            name,
            no_relay,
            allow_relay,
            access,
            code,
            ttl,
        } => {
            config::validate_name(&name, "token")?;
            if name == DEFAULT_TOKEN_NAME || tokens.tokens.contains_key(&name) {
                return Err(AppError::conflict(format!(
                    "token `{name}` already exists; to replace use `agent-cli-x token rotate {name}`"
                )));
            }
            let tok = util::random_hex(24);
            let restricted = access.resolve(&cfg, &home)?;
            let no_relay = no_relay || (restricted.is_some() && !allow_relay);
            let expires = Some(code_expiry(if code {
                ttl
            } else {
                Some(crate::policy::MAX_SECONDS)
            }));
            tokens.tokens.insert(
                name.clone(),
                TokenEntry {
                    sha256: util::sha256_hex(tok.as_bytes()),
                    created: util::now_iso(),
                    no_relay,
                    restricted,
                    expires,
                    scopes: Default::default(),
                    actions: Default::default(),
                },
            );
            config::save_tokens(&home, &tokens)?;
            issued(
                &name,
                &tok,
                "Issued",
                tokens.tokens[&name].expires,
                no_relay,
                tokens.tokens[&name].restricted.as_ref(),
            );
            if no_relay && !json {
                println!("This caller is barred from relaying: its exec on this machine can't use agent-cli-x to reach other nodes");
            }
        }
        TokenCmd::Set {
            name,
            no_relay,
            allow_relay,
            access,
            unrestricted,
        } => {
            if name == DEFAULT_TOKEN_NAME {
                return Err(AppError::bad_request(
                    "The default token can't be restricted; use a separate `token add <name> --no-relay` for this caller",
                ));
            }
            let Some(e) = tokens.tokens.get_mut(&name) else {
                return Err(AppError::not_found(format!("No token named `{name}`")));
            };
            let profile = access.resolve(&cfg, &home)?;
            if no_relay || allow_relay {
                e.no_relay = no_relay;
            } else if profile.is_some() && e.restricted.is_none() {
                e.no_relay = true;
            }
            let changed = unrestricted || profile.is_some();
            if unrestricted && cfg.policy.require_sandbox && e.restricted.is_some() {
                return Err(AppError::denied(
                    "keep administrator credentials separate on this peer; use policy grant for temporary access",
                ));
            }
            if changed {
                if profile.is_some() && e.restricted.is_none() && e.expires.is_none() {
                    e.expires = Some(code_expiry(Some(crate::policy::MAX_SECONDS)));
                }
                e.scopes.clear();
                e.actions.clear();
                e.restricted = profile;
            }
            config::save_tokens(&home, &tokens)?;
            let entry = &tokens.tokens[&name];
            if json {
                let mut v = json!({"name": name, "no_relay": entry.no_relay});
                if changed || entry.restricted.is_some() {
                    v["restricted"] = json!(entry.restricted);
                }
                println!("{v}");
            } else if changed {
                println!(
                    "token {name}: {}{}",
                    entry
                        .restricted
                        .as_ref()
                        .map_or_else(|| "unrestricted".into(), |p| profile_summary(&cfg, p)),
                    relay_note(entry.no_relay)
                );
            } else if no_relay {
                println!("token `{name}` relay disabled (takes effect within seconds on a running serve)");
            } else {
                println!("token `{name}` relay re-enabled (takes effect within seconds on a running serve)");
            }
        }
        TokenCmd::Rotate { name, ttl } => {
            let tok = util::random_hex(24);
            let mut expires = None;
            if name == DEFAULT_TOKEN_NAME {
                if ttl.is_some() {
                    return Err(AppError::bad_request(
                        "--ttl only applies to authorization codes (`token add <name> --code`)",
                    ));
                }
                config::replace_config_token(&home, &tok)?;
            } else {
                let Some(e) = tokens.tokens.get_mut(&name) else {
                    return Err(AppError::not_found(format!("No token named `{name}`")));
                };
                if e.expires.is_none() && ttl.is_some() {
                    return Err(AppError::bad_request(format!(
                        "`{name}` is a permanent token; --ttl only applies to authorization codes"
                    )));
                }
                e.actions.clear();
                for scope in e.scopes.values_mut() {
                    scope.until = None;
                }
                e.sha256 = util::sha256_hex(tok.as_bytes());
                e.created = util::now_iso();
                if e.expires.is_some() {
                    e.expires = Some(code_expiry(ttl));
                }
                expires = e.expires;
                config::save_tokens(&home, &tokens)?;
            }
            issued(
                &name,
                &tok,
                "Rotated",
                expires,
                tokens.tokens.get(&name).is_some_and(|e| e.no_relay),
                tokens.tokens.get(&name).and_then(|e| e.restricted.as_ref()),
            );
            if !json {
                println!("Old token invalidated (effective within seconds on a running serve); callers registered with it must re-run peer add");
            }
        }
        TokenCmd::Remove { name } => {
            if name == DEFAULT_TOKEN_NAME {
                return Err(AppError::bad_request(
                    "The default token can't be deleted; rotate it with `agent-cli-x token rotate default`",
                ));
            }
            if tokens.tokens.remove(&name).is_none() {
                return Err(AppError::not_found(format!("No token named `{name}`")));
            }
            config::save_tokens(&home, &tokens)?;
            if json {
                println!("{}", json!({"removed": name}));
            } else {
                println!("Revoked token `{name}` (effective within seconds on a running serve)");
            }
        }
        TokenCmd::List => {
            let now = util::unix_now();
            if json {
                let list: Vec<Value> = std::iter::once(
                    json!({"name": DEFAULT_TOKEN_NAME, "created": null, "no_relay": false}),
                )
                .chain(tokens.tokens.iter().map(|(n, e)| {
                    let mut v = json!({"name": n, "created": e.created, "no_relay": e.no_relay});
                    if let Some(p) = &e.restricted {
                        v["restricted"] = json!(p);
                    }
                    if let Some(x) = e.expires {
                        v["expires"] = json!(util::unix_iso(x));
                        v["expired"] = json!(e.expired(now));
                    }
                    v
                }))
                .collect();
                println!("{}", Value::Array(list));
            } else {
                println!("{DEFAULT_TOKEN_NAME}\t(config.toml)");
                for (n, e) in &tokens.tokens {
                    let flag = if e.no_relay { "\tno-relay" } else { "" };
                    let exp = match e.expires {
                        Some(x) if e.expired(now) => {
                            format!("\tcode expired {}", util::unix_iso(x))
                        }
                        Some(x) => format!("\tcode until {}", util::unix_iso(x)),
                        None => String::new(),
                    };
                    let scope = e
                        .restricted
                        .as_ref()
                        .map(|p| {
                            format!(
                                "\trestricted({}) {} read_project_env={} upload={} download={}",
                                p.workspace,
                                p.preset.name(),
                                p.read_project_env,
                                p.upload,
                                p.download
                            )
                        })
                        .unwrap_or_default();
                    println!("{n}\t{}{flag}{scope}{exp}", e.created);
                }
            }
        }
    }
    Ok(0)
}

/// 逐台执行 upgrade / restart：出问题时影响面最小，也便于看清是哪一台失败。
fn each_peer(
    spec: &str,
    json: bool,
    verb: &str,
    f: impl Fn(&Client) -> Result<Value>,
) -> Result<i32> {
    let peers = multi::resolve(spec)?;
    let mut results = Vec::new();
    let mut code = 0;
    for p in &peers {
        if !json {
            eprintln!("[agent-cli-x: {verb} {p} ...]");
        }
        match Client::load(p).and_then(|c| f(&c)) {
            Ok(v) => {
                if !json && v["skipped"] == true {
                    println!(
                        "{p}: already {}, skipped",
                        v["new_version"].as_str().unwrap_or("?")
                    );
                } else if !json {
                    let how = if v["restart"] == "exit" {
                        "restarted by service manager"
                    } else {
                        "restarted automatically"
                    };
                    let secs = v["ms"].as_u64().unwrap_or(0) as f64 / 1000.0;
                    let how = match v["kept_jobs"].as_u64() {
                        Some(n) if n > 0 => format!("{how}, {n} background jobs still running"),
                        _ => how.to_string(),
                    };
                    match v["new_version"].as_str() {
                        Some(new) => println!(
                            "{p}: {} → {new}({how}, took {secs:.1}s)",
                            v["old_version"].as_str().unwrap_or("?")
                        ),
                        None => println!("{p}: restarted({how}, took {secs:.1}s)"),
                    }
                }
                results.push(v);
            }
            Err(e) => {
                if code == 0 {
                    code = e.exit_code();
                }
                if !json {
                    println!("{p}: {verb} failed {e}");
                }
                results.push(json!({"peer": p, "error": http::error_json(&e)}));
            }
        }
    }
    if json {
        println!("{}", json!({"exit_code": code, "results": results}));
    }
    Ok(code)
}

fn set_port(peer: &str, port: u16, json: bool) -> Result<i32> {
    let v = client::admin::set_port(&Client::load(peer)?, port)?;
    if json {
        println!("{v}");
        return Ok(0);
    }
    let addr = v["addr"].as_str().unwrap_or_default();
    let names: Vec<&str> = v["updated_peers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str())
        .collect();
    println!(
        "{peer}: now listening on port {port}; local entry for {} updated to {addr}",
        names.join(", ")
    );
    println!("Other nodes that registered this machine must run: agent-cli-x peer set <name> --addr {addr}");
    Ok(0)
}

fn hub_command(cmd: HubCmd, json: bool) -> Result<i32> {
    let home = config::home_dir();
    match cmd {
        HubCmd::Serve { listen } => hub::server::serve(&home, &listen).map(|_| 0),
        HubCmd::Invite { host, port } => {
            let (cmd, others) = hub::server::invite(&home, host.as_deref(), port)?;
            if json {
                println!("{}", json!({"join": cmd, "other_ips": others}));
            } else {
                println!("{cmd}");
                print_other_ips(&others);
            }
            Ok(0)
        }
        HubCmd::Join {
            addr,
            key,
            fingerprint,
            advertise,
            relay,
        } => {
            let key = secret_arg(key, "--key")?;
            let (addr, fingerprint) = if addr.contains("://") {
                let addr = hub::websocket::validate_url(&addr)?;
                if fingerprint.is_some() {
                    return Err(AppError::bad_request(
                        "wss:// uses the HTTPS certificate for the hostname; omit --fingerprint",
                    ));
                }
                (addr, String::new())
            } else {
                let addr = hub::with_default_port(&addr, hub::DEFAULT_PORT);
                let Some(fingerprint) = fingerprint else {
                    let seen = client::discover_fingerprint(&addr)?;
                    return Err(AppError::fingerprint(format!(
                        "{addr} cert fingerprint is {seen}\nVerify it matches `agent-cli-x hub invite` on the hub machine, then join again with:\n  --fingerprint {seen}"
                    )));
                };
                (addr, fingerprint.trim().to_string())
            };
            let cfg = hub::HubConfig {
                addr,
                key,
                fingerprint,
                advertise,
                relay,
            };
            // 连得上、证书与密钥都对才保存
            hub::verify(&cfg)?;
            hub::save(&home, &cfg)?;
            if json {
                println!("{}", json!({"joined": cfg.addr, "relay_enabled": relay}));
            } else {
                println!(
                    "Joined hub {}; inbound relay {}; check `agent-cli-x hub status` in 10 s",
                    cfg.addr,
                    if relay { "on" } else { "off" }
                );
            }
            Ok(0)
        }
        HubCmd::Relay { mode } => {
            let mut cfg = hub::load(&home)?
                .ok_or_else(|| AppError::config("run `agent-cli-x hub join` first"))?;
            cfg.relay = mode == "on";
            if cfg.relay {
                hub::verify(&cfg)?;
            }
            hub::save(&home, &cfg)?;
            if json {
                println!("{}", json!({"relay_enabled": cfg.relay}));
            } else {
                println!("Inbound relay {mode}; check `agent-cli-x hub status` in 10 s");
            }
            Ok(0)
        }
        HubCmd::Status => {
            let cfg = hub::load(&home)?.ok_or_else(|| {
                AppError::config(
                    "no hub joined. Run `agent-cli-x hub invite` on the hub machine, then the command it prints here",
                )
            })?;
            let own = hub::own_fingerprint().unwrap_or_default();
            let found = hub::lookup(&cfg, &own)?;
            if json {
                println!(
                    "{}",
                    json!({
                        "hub": cfg.addr,
                        "registered": found.as_ref().is_some_and(|f| !f.addrs.is_empty()),
                        "relay_enabled": cfg.relay,
                        "relay_online": found.as_ref().is_some_and(|f| f.relay_online),
                        "addrs": found.as_ref().map(|f| &f.addrs),
                        "seen_secs": found.as_ref().filter(|f| !f.addrs.is_empty()).map(|f| f.seen_secs),
                    })
                );
            } else {
                println!(
                    "hub {} reachable; {}",
                    cfg.addr,
                    hub_record(&found, cfg.relay)
                );
            }
            Ok(0)
        }
        HubCmd::Leave => {
            match std::fs::remove_file(hub::config_path(&home)) {
                Ok(()) => println!("Left the hub"),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => println!("No hub joined"),
                Err(e) => return Err(e.into()),
            }
            Ok(0)
        }
    }
}

/// 本机在 hub 上的登记情况（`hub status` 与 doctor 共用）。
pub fn hub_record(found: &Option<hub::Found>, enabled: bool) -> String {
    let relay = if !enabled {
        "off"
    } else if found.as_ref().is_some_and(|f| f.relay_online) {
        "online"
    } else {
        "offline (check serve)"
    };
    let record = match found {
        Some(f) if !f.addrs.is_empty() => {
            format!("{} ({})", f.addrs.join(", "), hub::ago(f.seen_secs))
        }
        _ => "no address reported".into(),
    };
    format!("this machine: {record}, inbound relay {relay}")
}

/// `peer list` 的模糊匹配：每个（已小写的）词都要命中名称、节点名、地址、OS 或备注之一。
fn peer_matches(name: &str, p: &config::Peer, terms: &[String]) -> bool {
    let fields: Vec<String> = [
        Some(name),
        p.node_name.as_deref(),
        Some(p.addr.as_str()),
        p.os.as_deref(),
        p.remark.as_deref(),
        p.restricted_workspace.as_ref().map(|_| "restricted"),
        p.restricted_workspace.as_deref(),
    ]
    .into_iter()
    .flatten()
    .map(str::to_lowercase)
    .collect();
    terms
        .iter()
        .all(|t| fields.iter().any(|f| f.contains(t.as_str())))
}

/// `--token -` / `--key -` 从 stdin 读取，凭据不会出现在进程命令行里。
fn secret_arg(value: String, flag: &str) -> Result<String> {
    if value != "-" {
        return Ok(value);
    }
    let t = read_stdin()?.trim().to_string();
    if t.is_empty() {
        return Err(AppError::bad_request(format!("{flag} -: nothing on stdin")));
    }
    Ok(t)
}

fn pairing_fallbacks(addr: &str, fallback: Option<&str>) -> Result<Vec<String>> {
    let Some(value) = fallback else {
        return Ok(Vec::new());
    };
    let primary = addr
        .parse::<std::net::SocketAddrV4>()
        .map_err(|_| AppError::bad_request("--fallback requires a direct IPv4 address"))?;
    let mut others = Vec::new();
    for (n, item) in value.split(',').enumerate() {
        if n >= crate::netif::MAX_FALLBACKS {
            return Err(AppError::bad_request("at most 3 fallback addresses"));
        }
        let ip = item.parse::<std::net::Ipv4Addr>().map_err(|_| {
            AppError::bad_request("--fallback expects comma-separated IPv4 addresses")
        })?;
        if ip.is_unspecified() || ip.is_multicast() || ip.is_broadcast() {
            return Err(AppError::bad_request(
                "--fallback requires unicast IPv4 addresses",
            ));
        }
        let candidate = std::net::SocketAddrV4::new(ip, primary.port()).to_string();
        if candidate != addr && !others.contains(&candidate) {
            others.push(candidate);
        }
    }
    Ok(others)
}

// 只在首次配对前排除本机网卡地址，保留显式回环地址供端口转发和同机实例使用。
fn pairing_addresses(
    addr: String,
    fallback: Option<&str>,
    local: &[std::net::Ipv4Addr],
) -> Result<(String, Vec<String>)> {
    if matches!(
        addr.split_once(':'),
        Some((MISSING_PEER_IP | "<local-IP>", _))
    ) {
        return Err(AppError::bad_request(format!(
            "Missing peer IP. {PAIR_HINT}"
        )));
    }
    let others = pairing_fallbacks(&addr, fallback)?;
    let mut candidates = std::iter::once(addr).chain(others).filter(|candidate| {
        !candidate
            .parse::<std::net::SocketAddrV4>()
            .is_ok_and(|a| !a.ip().is_loopback() && local.contains(a.ip()))
    });
    let first = candidates.next().ok_or_else(|| {
        AppError::bad_request(format!(
            "All pairing addresses belong to this machine. {PAIR_HINT}"
        ))
    })?;
    Ok((first, candidates.collect()))
}

fn pairing_fingerprint(addr: &str, fingerprint: Option<&str>, multi: bool) -> Result<String> {
    let want = fingerprint.map(str::trim);
    // 中继用指纹路由，多地址邀请用同一指纹验证每条连接。两种场景都不能从陌生地址学习身份。
    if multi || addr == hub::relay::ADDR {
        let fp = want.unwrap_or_default().to_ascii_lowercase();
        if !fp
            .strip_prefix("sha256:")
            .is_some_and(|hex| hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(AppError::fingerprint(if multi {
                "--fallback requires --fingerprint from the peer's pairing command"
            } else {
                "hub:// requires --fingerprint from the peer's pairing command"
            }));
        }
        return Ok(fp);
    }
    let seen = client::discover_fingerprint(addr)?;
    let Some(want) = want else {
        return Err(AppError::fingerprint(format!(
            "{addr} cert fingerprint is {seen}\nVerify it matches `agent-cli-x fingerprint` on the peer, then register again with:\n  --fingerprint {seen}"
        )));
    };
    if !want.eq_ignore_ascii_case(&seen) {
        return Err(AppError::fingerprint(format!(
            "Fingerprint mismatch: expected {want}, got {seen}. Do not register; verify the peer's identity and retry"
        )));
    }
    Ok(seen)
}

fn peer(cmd: PeerCmd, json: bool) -> Result<i32> {
    let home = config::home_dir();
    match cmd {
        PeerCmd::Add {
            name,
            addr,
            token,
            fingerprint,
            fallback,
            remark,
        } => {
            config::validate_name(&name, "peer")?;
            let token = secret_arg(token, "--token")?;
            if let Some(r) = &remark {
                config::validate_remark(r)?;
            }
            let (addr, others) = pairing_addresses(
                config::normalize_addr(&addr),
                fallback.as_deref(),
                &crate::netif::local_ipv4s(),
            )?;
            let seen = pairing_fingerprint(&addr, fingerprint.as_deref(), fallback.is_some())?;
            let mut peers = config::load_peers(&home)?;
            let remark = remark
                .or_else(|| peers.peers.get(&name).and_then(|p| p.remark.clone()))
                .filter(|r| !r.is_empty());
            let mut p = Peer {
                addr: addr.clone(),
                token,
                fingerprint: seen,
                remark,
                ..Default::default()
            };
            let (addr, info) =
                Client::from_peer(&name, p.clone()).pairing_info(CALL_TIMEOUT, &others)?;
            p.addr.clone_from(&addr);
            p.absorb_info(&info);
            if let Some(id) = &p.node_id {
                if let Some((other, _)) = peers
                    .peers
                    .iter()
                    .find(|(n, q)| *n != &name && q.node_id.as_ref() == Some(id))
                {
                    eprintln!(
                        "[agent-cli-x: note: this machine is already registered as `{other}` (same node_id)]"
                    );
                }
            }
            peers.peers.insert(name.clone(), p);
            config::save_peers(&home, &peers)?;
            if json {
                println!("{}", json!({"added": name, "addr": addr, "info": info}));
            } else {
                println!("Registered peer {name} ({addr})");
                print_info(&name, &info);
            }
            Ok(0)
        }
        PeerCmd::Set {
            name,
            addr,
            token,
            remark,
        } => {
            if let Some(r) = &remark {
                config::validate_remark(r)?;
            }
            let mut peers = config::load_peers(&home)?;
            let Some(old) = peers.peers.get(&name) else {
                return Err(AppError::not_found(format!("Peer `{name}` not registered")));
            };
            let mut p = old.clone();
            let new_addr = addr.is_some();
            let verify = new_addr || token.is_some();
            if let Some(a) = addr {
                p.addr = config::normalize_addr(&a);
            }
            if let Some(t) = token {
                p.token = secret_arg(t, "--token")?;
            }
            if let Some(r) = remark {
                p.remark = Some(r).filter(|r| !r.is_empty());
            }
            // 指纹沿用登记时的：连得上且指纹一致才保存，防止误指到别的机器
            if verify {
                let mut c = Client::from_peer(&name, p.clone());
                if !new_addr {
                    c = c.with_hub();
                }
                let info = c.call("/v1/info", &json!({}), CALL_TIMEOUT)?;
                p.addr = c.addr();
                p.absorb_info(&info);
            }
            let addr = p.addr.clone();
            peers.peers.insert(name.clone(), p);
            config::save_peers(&home, &peers)?;
            if json {
                println!("{}", json!({"updated": name, "addr": addr}));
            } else {
                println!("Updated peer {name} ({addr})");
            }
            Ok(0)
        }
        PeerCmd::List { query } => {
            let mut peers = config::load_peers(&home)?;
            // 缓存缺系统信息的对端（旧版本登记的）：联网补全。补不全（离线或对端太旧）的
            // 记下尝试时间，24 小时内不再重试，避免每次 peer list 都卡在连接超时上
            const RETRY_SECS: i64 = 24 * 3600;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64);
            let missing: Vec<String> = peers
                .peers
                .iter()
                .filter(|(_, p)| p.os.is_none() || p.shell.is_none())
                .filter(|(_, p)| p.info_tried.is_none_or(|t| now - t >= RETRY_SECS))
                .map(|(n, _)| n.clone())
                .collect();
            if !missing.is_empty() {
                client::disable_version_warning();
                let got = multi::parallel(&missing, |p| (p.to_string(), multi::probe(p).ok()));
                let fresh: Vec<(&str, &Value)> = got
                    .iter()
                    .filter_map(|(p, r)| r.as_ref().map(|(v, _)| (p.as_str(), v)))
                    .collect();
                let _ = config::remember_peer_infos(&home, &fresh);
                peers = config::load_peers(&home)?;
                let mut tried = false;
                for n in &missing {
                    if let Some(p) = peers.peers.get_mut(n) {
                        if p.os.is_none() || p.shell.is_none() {
                            p.info_tried = Some(now);
                            tried = true;
                        }
                    }
                }
                if tried {
                    let _ = config::save_peers(&home, &peers);
                }
                if !fresh.is_empty() && !json {
                    let names: Vec<&str> = fresh.iter().map(|(n, _)| *n).collect();
                    eprintln!(
                        "[agent-cli-x: fetched system info for {}]",
                        names.join(", ")
                    );
                }
            }
            // 模糊过滤：在补全系统信息之后做，这样旧对端也能按 OS 命中
            let terms: Vec<String> = query
                .iter()
                .flat_map(|q| q.split_whitespace())
                .map(str::to_lowercase)
                .collect();
            if !terms.is_empty() {
                let total = peers.peers.len();
                peers.peers.retain(|n, p| peer_matches(n, p, &terms));
                if peers.peers.is_empty() {
                    eprintln!(
                        "No peer matches `{}` ({total} registered; matched against name/node name/IP/OS/remark). Run `agent-cli-x peer list` to see all",
                        terms.join(" ")
                    );
                    return Ok(1);
                }
            }
            if json {
                let list: Vec<Value> = peers
                    .peers
                    .iter()
                    .map(|(n, p)| {
                        let mut v = json!({
                            "name": n,
                            "addr": p.addr,
                            "node_name": p.node_name,
                            "node_id": p.node_id,
                            "os": p.os,
                            "arch": p.arch,
                            "shell": p.shell,
                            "posix": p.posix,
                            "fingerprint": p.fingerprint,
                        });
                        if let Some(ws) = &p.restricted_workspace {
                            v["restricted"] = json!(true);
                            v["default_workspace"] = json!(ws);
                        }
                        if let Some(remark) = &p.remark {
                            v["remark"] = json!(remark);
                        }
                        v
                    })
                    .collect();
                println!("{}", Value::Array(list));
            } else if peers.peers.is_empty() {
                println!(
                    "No peers registered. Use `agent-cli-x peer add <name> <IP:port> --token <token>`"
                );
            } else {
                for (n, p) in &peers.peers {
                    // 系统/架构与 shell 来自登记或最近一次 info 的缓存；缺失时显示 -
                    let platform = match (&p.os, &p.arch) {
                        (Some(o), Some(a)) => format!("{o}/{a}"),
                        (Some(o), None) => o.clone(),
                        _ => "-".into(),
                    };
                    println!(
                        "{n}\t{}\t{}\t{platform}\t{}{}",
                        p.addr,
                        p.restricted_workspace.as_ref().map_or_else(
                            || format!(
                                "{} ({})",
                                p.node_name.as_deref().unwrap_or("-"),
                                p.node_id.as_deref().unwrap_or("-")
                            ),
                            |ws| format!("restricted({ws})")
                        ),
                        p.shell
                            .as_deref()
                            .map_or("-".into(), |sh| config::shell_label(sh, p.posix.as_deref())),
                        p.remark
                            .as_ref()
                            .map_or(String::new(), |r| format!("\t{r}"))
                    );
                }
            }
            Ok(0)
        }
        PeerCmd::Remove { name } => {
            let mut peers = config::load_peers(&home)?;
            if peers.peers.remove(&name).is_none() {
                return Err(AppError::not_found(format!("Peer `{name}` not registered")));
            }
            config::save_peers(&home, &peers)?;
            println!("Removed peer {name}");
            Ok(0)
        }
    }
}

fn exec_body(
    cwd: Option<String>,
    shell: Option<String>,
    timeout: Option<u64>,
    envs: Vec<String>,
    command: String,
) -> Result<Value> {
    let mut env = BTreeMap::new();
    for kv in envs {
        let (k, v) = kv
            .split_once('=')
            .ok_or_else(|| AppError::bad_request(format!("--env `{kv}` must be KEY=VALUE")))?;
        env.insert(k.to_string(), v.to_string());
    }
    Ok(json!({"cmd": command, "cwd": cwd, "shell": shell, "timeout_secs": timeout, "env": env}))
}

/// 读取 --script 的内容：去掉 BOM、统一为 LF（sh 不认 CRLF）；cmd 不支持多行脚本。
fn script_text(f: &std::path::Path, shell: Option<&str>) -> Result<String> {
    let raw = if f.as_os_str() == "-" {
        read_stdin()?
    } else {
        read_local_text(&f.to_path_buf())?
    };
    let text = raw.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    if text.trim().is_empty() {
        return Err(AppError::bad_request("Script is empty"));
    }
    if shell.is_some_and(|s| s.eq_ignore_ascii_case("cmd")) && text.trim_end().contains('\n') {
        return Err(AppError::bad_request(
            "cmd doesn't support multi-line --script; use pwsh / powershell, or write a .bat first and run it",
        ));
    }
    Ok(text)
}

/// `exec --stdin` 的数据上限（Base64 后仍在对端默认请求体上限之内）。
const STDIN_MAX: u64 = 8 * 1024 * 1024;

fn stdin_bytes(f: &std::path::Path) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    if f.as_os_str() == "-" {
        if std::io::stdin().is_terminal() {
            return Err(AppError::bad_request(
                "--stdin - needs piped input (e.g. `cat f | agent-cli-x exec ...`) or a file path",
            ));
        }
        std::io::stdin()
            .take(STDIN_MAX + 1)
            .read_to_end(&mut data)?;
    } else {
        std::fs::File::open(f)
            .map_err(|e| AppError::not_found(format!("cannot open {}: {e}", f.display())))?
            .take(STDIN_MAX + 1)
            .read_to_end(&mut data)?;
    }
    if data.len() as u64 > STDIN_MAX {
        return Err(AppError::bad_request(format!(
            "--stdin data exceeds {} MB; upload it with put and redirect the file in the command",
            STDIN_MAX >> 20
        )));
    }
    Ok(data)
}

/// `out_file`：stdout 完整写入该本地文件（不进上下文），结束时只报告字节数与行数。
fn exec(
    peer: &str,
    body: &Value,
    timeout: Option<u64>,
    full: bool,
    smart: bool,
    json: bool,
    out_file: Option<&std::path::Path>,
) -> Result<i32> {
    let client = Client::load(peer)?;
    // 读超时要覆盖远端命令的最长运行时间
    let read_timeout = Duration::from_secs(timeout.unwrap_or(3600) + 60);
    let mut out = ExecOutput::new(json, full, smart, peer);
    let mut exit: Option<Value> = None;
    let mut file = match out_file {
        Some(p) => Some(std::io::BufWriter::new(std::fs::File::create(p).map_err(
            |e| AppError::io(format!("cannot create {}: {e}", p.display())),
        )?)),
        None => None,
    };
    let (mut bytes, mut lines, mut last) = (0u64, 0u64, b'\n');
    client.stream(multi::exec_path(body), body, read_timeout, |v| {
        match v["t"].as_str() {
            Some("out") => {
                let d = v["d"].as_str().unwrap_or_default();
                match file.as_mut() {
                    Some(f) => {
                        std::io::Write::write_all(f, d.as_bytes())?;
                        bytes += d.len() as u64;
                        lines += d.matches('\n').count() as u64;
                        if let Some(b) = d.as_bytes().last() {
                            last = *b;
                        }
                    }
                    None => out.feed(false, d),
                }
            }
            Some("err") => out.feed(true, v["d"].as_str().unwrap_or_default()),
            Some("exit") => exit = Some(v),
            _ => {}
        }
        Ok(())
    })?;
    let exit = exit
        .ok_or_else(|| AppError::connect("Connection lost before the exit code arrived (command may still be running on the peer)"))?;
    let mut summary = None;
    if let (Some(mut f), Some(p)) = (file, out_file) {
        std::io::Write::flush(&mut f)?;
        if last != b'\n' {
            lines += 1;
        }
        let path = dunce::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        out.set_extra("out", json!(path.to_string_lossy()));
        out.set_extra("out_bytes", json!(bytes));
        out.set_extra("out_lines", json!(lines));
        summary = Some(format!(
            "[agent-cli-x: stdout → {} ({lines} lines, {})]",
            path.display(),
            human_size(bytes)
        ));
    }
    let code = out.finish(&exit);
    if smart && !json {
        eprintln!("[agent-cli-x: exit {}, {} ms]", exit["code"], exit["ms"]);
    }
    if let (Some(s), false) = (summary, json) {
        eprintln!("{s}");
    }
    Ok(code)
}

fn start_job(peer: &str, body: &Value, json: bool) -> Result<i32> {
    let v = Client::load(peer)?.call("/v1/jobs/start", body, CALL_TIMEOUT)?;
    if json {
        println!("{v}");
    } else {
        let id = v["job_id"].as_str().unwrap_or_default();
        println!(
            "Started job {id} in background (cwd {})",
            v["cwd"].as_str().unwrap_or_default()
        );
        println!("  Logs: agent-cli-x job logs {peer} {id} --follow");
        println!("  Kill: agent-cli-x job kill {peer} {id}");
    }
    Ok(0)
}

fn job(cmd: JobCmd, json: bool) -> Result<i32> {
    match cmd {
        JobCmd::List { peer, limit } => {
            let v = Client::load(&peer)?.call(
                "/v1/jobs/list",
                &json!({"limit": limit}),
                CALL_TIMEOUT,
            )?;
            if json {
                println!("{v}");
                return Ok(0);
            }
            let jobs = v["jobs"].as_array().cloned().unwrap_or_default();
            if jobs.is_empty() {
                println!("No background jobs");
            }
            for j in jobs {
                let cmd: String = j["cmd"]
                    .as_str()
                    .unwrap_or_default()
                    .chars()
                    .take(80)
                    .collect();
                let code = if j["code"].is_null() {
                    "-".to_string()
                } else {
                    j["code"].to_string()
                };
                println!(
                    "{}\t{}\t{code}\t{}\t{cmd}",
                    j["id"].as_str().unwrap_or_default(),
                    j["status"].as_str().unwrap_or_default(),
                    j["started"].as_str().unwrap_or_default()
                );
            }
            Ok(0)
        }
        JobCmd::Kill { peer, id } => {
            let v = Client::load(&peer)?.call("/v1/jobs/kill", &json!({"id": id}), CALL_TIMEOUT)?;
            if json {
                println!("{v}");
            } else {
                match v["status"].as_str() {
                    Some("killing") => {
                        println!(
                            "Kill requested: {id} (not yet confirmed; check later with job list)"
                        )
                    }
                    _ => println!("Killed job: {id}"),
                }
            }
            Ok(0)
        }
        JobCmd::Logs {
            peer,
            id,
            follow,
            log: LogArgs { full, smart },
            offset,
        } => {
            let client = Client::load(&peer)?;
            // follow 时服务端每 15 秒发心跳，读超时只需覆盖心跳间隔
            let read_timeout = Duration::from_secs(if follow { 120 } else { 60 });
            let mut out = ExecOutput::new(json, full, smart, &peer);
            let mut end = None;
            let mut next = offset;
            let result = client.stream(
                "/v1/jobs/log",
                &json!({"id": id, "follow": follow, "offset": offset}),
                read_timeout,
                |v| {
                    match v["t"].as_str() {
                        Some("out") => {
                            let text = v["d"].as_str().unwrap_or_default();
                            out.feed(false, text);
                            next = next
                                .checked_add(text.len() as u64)
                                .ok_or_else(|| AppError::io("job offset overflow"))?;
                        }
                        Some("end") => end = Some(v),
                        Some("error") => {
                            return Err(AppError::io(
                                v["message"].as_str().unwrap_or("job log read failed"),
                            ))
                        }
                        _ => {}
                    }
                    Ok(())
                },
            );
            let mut end = match result.and_then(|_| {
                end.ok_or_else(|| AppError::connect("Connection lost before job status arrived"))
            }) {
                Ok(v) => v,
                Err(e) if next == offset => return Err(e),
                Err(e) => {
                    // Only fully decoded frames are acknowledged. Flush the partial
                    // view and its recovery log before reporting a resume point.
                    out.set_extra("status", json!("unknown"));
                    out.set_extra("exit_code", Value::Null);
                    out.set_extra("offset", json!(next));
                    out.set_extra("error", json!(e.message));
                    out.finish(&json!({}));
                    return Err(AppError::new(
                        &e.code,
                        format!(
                            "{}; resume: agent-cli-x job logs {peer} {id} --offset {next}",
                            e.message
                        ),
                    ));
                }
            };
            if end["offset"].as_u64() != Some(next) {
                return Err(AppError::new(
                    "unsupported",
                    format!(
                        "inconsistent job offset; check peer version with agent-cli-x info {peer}"
                    ),
                ));
            }
            let status = end["status"].as_str().unwrap_or("unknown").to_owned();
            out.set_extra("status", json!(status));
            out.set_extra("offset", json!(next));
            if let Some(err) = end["log_error"].as_str() {
                out.set_extra("remote_log_error", json!(err));
                eprintln!("[agent-cli-x: incomplete remote log: {err}; check disk on {peer}]");
            }
            match status.as_str() {
                "running" => {
                    end["code"] = json!(0);
                    out.set_extra("exit_code", Value::Null);
                    if !json {
                        eprintln!("[agent-cli-x: job still running; agent-cli-x job logs {peer} {id} --offset {next} --follow]");
                    }
                }
                "lost" => {
                    end["code"] = json!(1);
                    out.set_extra("exit_code", Value::Null);
                    eprintln!("[agent-cli-x: job process is gone (machine restarted or process killed); result unknown]");
                }
                "killed" => {
                    end["code"] = json!(137);
                    eprintln!("[agent-cli-x: job was killed]");
                }
                "exited" | "timed_out" if end["code"].is_i64() => {}
                _ => {
                    out.set_extra("exit_code", Value::Null);
                    end["code"] = json!(1);
                    eprintln!("[agent-cli-x: result unknown; check agent-cli-x job list {peer}]");
                }
            }
            let code = out.finish(&end);
            if !json && !full && matches!(status.as_str(), "exited" | "timed_out") {
                let elapsed = end["ms"]
                    .as_u64()
                    .map(|n| format!(", {n} ms"))
                    .unwrap_or_default();
                eprintln!(
                    "[agent-cli-x: job {status}, exit {}{elapsed}, offset {next}]",
                    end["code"]
                );
            }
            Ok(code)
        }
    }
}

fn cp(
    src_peer: &str,
    src: &str,
    dst_peer: &str,
    dest: &str,
    exclude: &[String],
    json: bool,
) -> Result<i32> {
    let sc = Client::load(src_peer)?;
    let dc = Client::load(dst_peer)?;
    let dinfo = dc.call("/v1/info", &json!({}), CALL_TIMEOUT)?;
    let _ = config::remember_peer_infos(&config::home_dir(), &[(dst_peer, &dinfo)]);
    let direct = dinfo["features"]
        .as_array()
        .is_some_and(|f| f.iter().any(|x| x == "put_stream"));
    let started = std::time::Instant::now();
    let mut v = if direct {
        let show = !json && std::io::stderr().is_terminal();
        let mut last = std::time::Instant::now();
        let r = client::transfer::relay(&sc, src, &dc, dest, exclude, |files, bytes| {
            if show && last.elapsed() >= Duration::from_millis(500) {
                last = std::time::Instant::now();
                eprint!(
                    "\r[agent-cli-x: forwarded {files} files ({})]   ",
                    human_size(bytes)
                );
            }
        });
        if show {
            eprint!("\r\x1b[K");
        }
        let mut v = r?;
        v["via"] = json!("relay");
        v
    } else {
        // 目标端版本较旧：经本机临时目录中转，结束后删除
        let tmp = std::env::temp_dir().join(format!("agent-cli-x-cp-{}", util::random_hex(4)));
        std::fs::create_dir_all(&tmp)?;
        let r = (|| {
            let got = client::transfer::get(&sc, src, &tmp, exclude)?;
            let local = PathBuf::from(got["dest"].as_str().unwrap_or_default());
            client::transfer::put(&dc, &local, dest, &[])
        })();
        let _ = std::fs::remove_dir_all(&tmp);
        let mut v = r?;
        v["via"] = json!("local_temp");
        if !json {
            eprintln!(
                "[agent-cli-x: {dst_peer} version {} lacks direct transfer; relayed via local temp dir (deleted); upgrade the peer for direct transfer]",
                dinfo["version"].as_str().unwrap_or("?")
            );
        }
        v
    };
    let ms = started.elapsed().as_millis() as u64;
    v["ms"] = json!(ms);
    if json {
        println!("{v}");
    } else {
        let bytes = v["bytes"].as_u64().unwrap_or(0);
        println!(
            "Copied {} files ({}, {:.1}s, {}/s): {src_peer} {src} → {dst_peer} {}",
            v["files"],
            human_size(bytes),
            ms as f64 / 1000.0,
            human_size(bytes * 1000 / ms.max(1)),
            v["dest"].as_str().unwrap_or_default()
        );
        print_operation(&v, dst_peer, false);
    }
    Ok(0)
}

/// read 不给结束行时，单次最多读取的行数 / KB 数。
const READ_WINDOW_LINES: usize = 2000;
const READ_WINDOW_KB: u64 = 64;

fn unsupported_options(peer: &str, flags: &str) -> AppError {
    AppError::bad_request(format!(
        "peer does not support {flags}. Run agent-cli-x upgrade {peer}"
    ))
}

fn check_pagination_support(v: &Value, offset: usize, full: bool, peer: &str) -> Result<()> {
    if (offset > 0 || full) && v.get("next_offset").is_none() {
        return Err(unsupported_options(peer, "--offset/--full"));
    }
    Ok(())
}

fn next_read_start(v: &Value) -> Option<u64> {
    if let Some(next) = v.get("next_start") {
        return next.as_u64();
    }
    let first = v["start"].as_u64().unwrap_or(1);
    let last = v["end"].as_u64().unwrap_or(0);
    (last >= first
        && (v["truncated"].as_bool() == Some(true)
            || v["total_lines"].as_u64().is_some_and(|t| last < t)))
    .then(|| last.saturating_add(1))
}

fn print_page_hint(v: &Value, max: usize, kind: &str, peer: &str) {
    if let Some(next) = v["next_offset"].as_u64() {
        eprintln!(
            "[agent-cli-x: more {kind} (at least 1), continue with --offset {next} --max {max}]"
        );
    }
    if let Some(cut) = v["omitted_chars"].as_u64().filter(|n| *n > 0) {
        eprintln!("[agent-cli-x: {cut} characters omitted, add --full for complete rows]");
    }
    if v.get("next_offset").is_none() && v["truncated"].as_bool() == Some(true) {
        eprintln!("[agent-cli-x: more {kind}, old peer has no pagination. Narrow scope or run agent-cli-x upgrade {peer}]");
    }
}

type LineRange = (Option<usize>, Option<usize>);

fn parse_line_range(spec: &str) -> Result<LineRange> {
    let (a, b) = spec.split_once(':').unwrap_or((spec, spec));
    let p = |s: &str| -> Result<Option<usize>> {
        if s.trim().is_empty() {
            Ok(None)
        } else {
            s.trim().parse::<usize>().map(Some).map_err(|_| {
                AppError::bad_request(format!("line range `{spec}` must be START:END"))
            })
        }
    };
    Ok((p(a)?, p(b)?))
}

/// `path#START:END` → (path, 范围)。`#` 后面不像行号范围时整体当作路径。
fn split_path_range(raw: &str) -> (&str, Option<LineRange>) {
    match raw.rsplit_once('#') {
        Some((p, spec))
            if !p.is_empty()
                && !spec.is_empty()
                && spec.chars().all(|c| c.is_ascii_digit() || c == ':') =>
        {
            match parse_line_range(spec) {
                Ok(r) => (p, Some(r)),
                Err(_) => (raw, None),
            }
        }
        _ => (raw, None),
    }
}

/// read 遇到图片时直接下载到本地临时目录，让调用方用自己的读图能力查看。
const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp"];

fn is_image_path(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, ext)| IMAGE_EXTS.iter().any(|e| ext.eq_ignore_ascii_case(e)))
}

fn fetch_image(client: &Client, peer: &str, path: &str) -> Result<Value> {
    let name = path.rsplit(['/', ':', '\\']).next().unwrap_or(path);
    let dir = std::env::temp_dir().join("agent-cli-x").join(peer);
    std::fs::create_dir_all(&dir)?;
    let v = client::transfer::get(client, path, &dir.join(name), &[])?;
    Ok(json!({"path": path, "image": v["dest"], "bytes": v["bytes"]}))
}

fn print_image(v: &Value, json: bool) {
    if json {
        println!("{v}");
    } else {
        println!(
            "image {} downloaded to {} ({}); open that local file to view it",
            v["path"].as_str().unwrap_or_default(),
            v["image"].as_str().unwrap_or_default(),
            human_size(v["bytes"].as_u64().unwrap_or(0))
        );
    }
}

/// 读一个文本文件。`window` = 本次窗口还剩的 (行数, KB)；给了结束行时不受窗口限制。
fn read_call(client: &Client, path: &str, range: LineRange, window: (usize, u64)) -> Result<Value> {
    let (start, end) = range;
    // 没给结束行时只读一个窗口（行数 + 字节双上限），避免一次把大文件整个读进上下文
    let windowed = end.is_none();
    let (end, max_kb) = if windowed {
        let s = start.unwrap_or(1).max(1);
        (Some(s.saturating_add(window.0 - 1)), Some(window.1))
    } else {
        (end, None)
    };
    client.call(
        "/v1/fs/read",
        &json!({"path": path, "start": start, "end": end, "max_kb": max_kb, "windowed": windowed}),
        CALL_TIMEOUT,
    )
}

fn read(
    peer: &str,
    paths: &[String],
    lines: Option<String>,
    number: bool,
    json: bool,
) -> Result<i32> {
    let default_range = match lines.as_deref() {
        Some(spec) => parse_line_range(spec)?,
        None => (None, None),
    };
    let client = Client::load(peer)?;
    if let [raw] = paths {
        let (path, range) = split_path_range(raw);
        if is_image_path(path) {
            print_image(&fetch_image(&client, peer, path)?, json);
            return Ok(0);
        }
        let range = range.unwrap_or(default_range);
        let v = read_call(&client, path, range, (READ_WINDOW_LINES, READ_WINDOW_KB))?;
        print_read(&v, peer, path, number, json, false);
        return Ok(0);
    }
    // 多个文件：共用一个窗口预算，读不下的列出来让调用方另起一次
    let (mut left_lines, mut left_bytes) = (READ_WINDOW_LINES, READ_WINDOW_KB * 1024);
    let (mut code, mut files, mut skipped) = (0, Vec::new(), Vec::new());
    for raw in paths {
        let (path, range) = split_path_range(raw);
        let range = range.unwrap_or(default_range);
        let res = if is_image_path(path) {
            fetch_image(&client, peer, path)
        } else if range.1.is_none() && (left_lines == 0 || left_bytes < 1024) {
            skipped.push(raw.as_str());
            continue;
        } else {
            read_call(&client, path, range, (left_lines, left_bytes / 1024))
        };
        let v = match res {
            Ok(v) => v,
            Err(e) => {
                if code == 0 {
                    code = e.exit_code();
                }
                if json {
                    files.push(json!({"path": path, "error": e.code, "message": e.message}));
                } else {
                    eprintln!("{path}: {e}");
                }
                continue;
            }
        };
        if v.get("image").is_some() {
            if json {
                files.push(v);
            } else {
                print_image(&v, false);
            }
            continue;
        }
        if range.1.is_none() {
            let (first, last) = (
                v["start"].as_u64().unwrap_or(1),
                v["end"].as_u64().unwrap_or(0),
            );
            let used = last.saturating_add(1).saturating_sub(first) as usize;
            left_lines = left_lines.saturating_sub(used);
            left_bytes =
                left_bytes.saturating_sub(v["content"].as_str().map_or(0, str::len) as u64);
        }
        if json {
            files.push(v);
        } else {
            println!("==> {path} <==");
            print_read(&v, peer, path, number, false, true);
        }
    }
    if json {
        println!("{}", json!({"files": files, "skipped": skipped}));
    } else if !skipped.is_empty() {
        eprintln!(
            "[agent-cli-x: shared read window ({READ_WINDOW_LINES} lines / {READ_WINDOW_KB}KB) used up; not read: {}; read them in another call]",
            skipped.join(" ")
        );
    }
    Ok(code)
}

/// 打印一次 read 的结果和续读提示。`multi` 时续读提示用 `path#N:` 形式。
fn print_read(v: &Value, peer: &str, path: &str, number: bool, json: bool, multi: bool) {
    if json {
        println!("{v}");
        if v.get("next_start").is_some() {
            return;
        }
    }
    let content = v["content"].as_str().unwrap_or_default();
    let first = v["start"].as_u64().unwrap_or(1) as usize;
    if !json && number {
        for (i, line) in content.split_inclusive('\n').enumerate() {
            print!("{:>6}\t{line}", first + i);
        }
        if !content.is_empty() && !content.ends_with('\n') {
            println!();
        }
    } else if !json {
        print!("{content}");
        if multi && !content.is_empty() && !content.ends_with('\n') {
            println!();
        }
    }
    let total = v["total_lines"].as_u64();
    let last = v["end"].as_u64().unwrap_or(0);
    let next_start = next_read_start(v);
    if let Some(next) = next_start {
        let cont = if multi {
            format!("agent-cli-x read {peer} {path}#{next}:")
        } else {
            format!("--lines {next}:")
        };
        eprintln!(
            "\n[agent-cli-x: {}showing lines {first}-{last} of {} ({} lines omitted); continue with {cont}]",
            if multi { format!("{path}: ") } else { String::new() },
            total.map(|t| t.to_string()).unwrap_or_else(|| "?".into()),
            v["omitted_lines"].as_u64().map(|n| n.to_string()).unwrap_or_else(|| "at least 1".into()),
        );
    }
    if let Some(bytes) = v["omitted_bytes"].as_u64().filter(|n| *n > 0) {
        eprintln!("[agent-cli-x: {bytes} bytes omitted from long lines; full text: agent-cli-x get {peer} {path} <local>]");
    }
    if v.get("next_start").is_none()
        && last < first as u64
        && v["truncated"].as_bool() == Some(true)
    {
        eprintln!("[agent-cli-x: old peer cannot return this long line; full text: agent-cli-x get {peer} {path} <local>]");
    }
}

fn print_info(name: &str, v: &Value) {
    if v["restricted"] == true {
        println!(
            "{name}  restricted  {}/{}  shell: {}  workspace: {}  upload: {}  download: {}",
            v["os"].as_str().unwrap_or("?"),
            v["arch"].as_str().unwrap_or("?"),
            v["shell"].as_str().unwrap_or("?"),
            v["default_workspace"].as_str().unwrap_or("?"),
            v["upload"],
            v["download"]
        );
        if let Some(preset) = v["preset"].as_str() {
            println!(
                "Preset: {preset}  read_project_env: {}",
                v["read_project_env"]
            );
        }
        if v["sandbox"] == true {
            println!(
                "Linux sandbox required. Network: {}. Project mounted at /work.",
                v["sandbox_network"].as_str().unwrap_or("unknown")
            );
        } else {
            println!("Host queries, proxy, forwarding, desktop and admin denied. Commands are not sandboxed.");
        }
        return;
    }
    println!(
        "{name} → node {} ({}){}",
        v["node_name"].as_str().unwrap_or("?"),
        v["node_id"].as_str().unwrap_or("-"),
        if v["via_hub"] == true { " via hub" } else { "" }
    );
    if let Some(remark) = v["remark"].as_str() {
        println!("  remark: {remark}");
    }
    let ver = v["version"].as_str().unwrap_or("?");
    println!(
        "  host {}  {}/{}  agent-cli-x {ver}{}  default shell: {}",
        v["hostname"].as_str().unwrap_or("?"),
        v["os"].as_str().unwrap_or("?"),
        v["arch"].as_str().unwrap_or("?"),
        if ver != http::VERSION {
            format!(" (local {}; use upgrade to sync)", http::VERSION)
        } else {
            String::new()
        },
        config::shell_label(
            v["shell"].as_str().unwrap_or("?"),
            v["posix"]["mode"].as_str()
        )
    );
    print_toolchain(name, v);
    if let Some(user) = v["exec_user"].as_str() {
        let elevated = match (v["exec_elevated"] == true, v["os"] == "windows") {
            (true, true) => ", admin",
            (true, false) => ", root",
            _ => "",
        };
        println!(
            "  exec identity: {user}{elevated} (exec is not bound by the path rules/deny list below, only the command deny list)"
        );
    }
    if let Some(e) = v["config_error"].as_str() {
        println!(
            "  Config error: config.toml is invalid, running with the last good config ({e}). After fixing run `agent-cli-x restart {name}`"
        );
    }
    if v["desktop"]["supported"] == true {
        println!(
            "  desktop capture: {}",
            if v["desktop"]["capture_allowed"] == true {
                "enabled"
            } else {
                "disabled (policy.desktop_capture = true to enable)"
            }
        );
    }
    if v["net_proxy"] == true {
        println!("  network proxy: enabled (agent-cli-x proxy {name} -- <command>)");
    }
    if v["port_forward"] == false {
        println!("  port forward: disabled (policy.port_forward = true to enable)");
    }
    if v["caller_no_relay"] == true {
        println!(
            "  Relay barred for you: your ({}) exec on this machine can't use agent-cli-x to reach other nodes",
            v["caller"].as_str().unwrap_or("?")
        );
    }
    let def = v["default_workspace"].as_str();
    if v["auto_workspace"] == true {
        println!("  workspace home is automatic (none configured). Add dirs: agent-cli-x workspace add {name} <ws-name> <dir> [--default]");
    } else if v["workspaces"].as_array().is_some_and(|w| w.is_empty()) {
        println!("  no workspace: exec and file commands are refused. Add one: agent-cli-x workspace add {name} <ws-name> <dir> --default");
    }
    for w in v["workspaces"].as_array().into_iter().flatten() {
        let n = w["name"].as_str().unwrap_or_default();
        println!(
            "  workspace {n}{} = {}",
            if Some(n) == def { " (default)" } else { "" },
            w["path"].as_str().unwrap_or_default()
        );
    }
    let deny: Vec<&str> = v["deny_paths"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str())
        .collect();
    if !deny.is_empty() {
        println!("  denied: {}", deny.join(", "));
    }
    let rules: Vec<String> = v["path_rules"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| {
            format!(
                "{}={}",
                r["path"].as_str().unwrap_or_default(),
                r["allow"].as_str().unwrap_or_default()
            )
        })
        .collect();
    if !rules.is_empty() {
        println!(
            "  path permissions (r read, c create, u update, d delete): {}",
            rules.join(", ")
        );
    }
}

/// info 里的开发工具、POSIX 工具与 bash（旧版本对端没有这些字段时不输出）。
fn print_toolchain(name: &str, v: &Value) {
    let list = |k: &str| -> Vec<String> {
        v[k].as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(str::to_string))
            .collect()
    };
    if v.get("tools").is_some() {
        let tools = list("tools");
        println!(
            "  tools: {}",
            if tools.is_empty() {
                "none of the common ones on PATH".to_string()
            } else {
                tools.join(" ")
            }
        );
    }
    let p = &v["posix"];
    if let (Some(kind), Some(dir)) = (p["kind"].as_str(), p["dir"].as_str()) {
        let how = if p["mode"] == "full" {
            "ls/cat/cp/mv/rm/sort/tee/diff/find/timeout are POSIX too (PowerShell: Get-ChildItem, Get-Content, Remove-Item ...)"
        } else {
            "grep/sed/head/tail/wc/xargs ... on PATH; ls/cat/cp/mv/rm/sort stay PowerShell"
        };
        println!("  posix tools: {kind} ({dir}); {how}");
    } else if v["os"] == "windows" && v.get("tools").is_some() {
        println!("  posix tools: none (install WinuxCmd or uutils coreutils, or set policy.posix_dir; restart serve after installing)");
    }
    if v["os"] == "windows" {
        match v["bash"].as_str() {
            Some("git") => println!("  --shell bash: Git Bash"),
            Some(k) if v.get("bash").is_some() => println!("  --shell bash: {k}"),
            _ if v.get("bash").is_some() => {
                println!(
                    "  --shell bash: unavailable (install Git for Windows; WSL's bash is not used)"
                )
            }
            _ => {}
        }
    }
    for (k, what) in [
        ("posix_error", "posix tools"),
        ("login_env_error", "login env"),
    ] {
        if let Some(e) = v[k].as_str() {
            println!("  {what} problem: {e} (fix on {name}, then `agent-cli-x restart {name}`)");
        }
    }
}

/// sync 结果：一行摘要，列出最多 SYNC_LIST 条变更（+ 写入，- 删除）；
/// 另一侧较新而未动的文件、冲突（dry run）、无权限的文件在 stderr 提示。
fn print_sync(peer: &str, v: &Value, json: bool) {
    if json {
        println!("{v}");
        return;
    }
    let pull = v["pull"] == true;
    let dry = v["dry_run"] == true;
    let n = |k: &str| v[k].as_u64().unwrap_or(0);
    let (sent, del) = (
        n(if pull { "downloaded" } else { "uploaded" }),
        n("deleted"),
    );
    let bytes = human_size(n("bytes"));
    let unchanged = n("unchanged");
    let (target, verb, verb_past) = if pull {
        (
            v["local"].as_str().unwrap_or_default(),
            "download",
            "downloaded",
        )
    } else {
        (v["dest"].as_str().unwrap_or_default(), "upload", "uploaded")
    };
    if sent == 0 && del == 0 {
        println!("{target} is up to date ({unchanged} files unchanged)");
    } else if dry {
        println!("Would {verb} {sent} files ({bytes}), delete {del} in {target}; {unchanged} unchanged (dry run)");
    } else {
        println!(
            "Synced {target}: {sent} {verb_past} ({bytes}), {del} deleted, {unchanged} unchanged"
        );
    }
    for c in v["changed"].as_array().into_iter().flatten() {
        println!("{}", c.as_str().unwrap_or_default().escape_debug());
    }
    let omitted = n("changed_omitted");
    if omitted > 0 {
        println!("... {omitted} more (all of them: --dry-run --json before syncing)");
    }
    print_operation(v, peer, false);
    if let Some(dir) = v["backup"].as_str() {
        println!("  replaced/deleted local files backed up in {dir}");
    }
    let names = |k: &str| -> String {
        let list: Vec<&str> = v[k]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str())
            .collect();
        let more = n(&format!("{k}_count")) as usize > list.len();
        format!("{}{}", list.join(", "), if more { ", ..." } else { "" })
    };
    if let Some(c) = v["conflicts_count"].as_u64() {
        println!("{c} conflicts (changed on both sides; a real sync stops with exit 105):");
        for x in v["conflicts"].as_array().into_iter().flatten() {
            println!("! {}", x.as_str().unwrap_or_default().escape_debug());
        }
    }
    if let Some(c) = v["ahead_count"].as_u64() {
        if pull {
            eprintln!("[agent-cli-x: left {c} local changes alone (newer here; push them with sync without --pull): {}]", names("ahead"));
        } else {
            eprintln!("[agent-cli-x: left {c} files alone that changed on the peer since the last sync (bring them here with --pull, or overwrite with --force): {}]", names("ahead"));
        }
    }
    if let Some(c) = v["denied_count"].as_u64() {
        let what = if pull { "reading" } else { "writing" };
        eprintln!(
            "[agent-cli-x: skipped {c} files the peer's path rules don't allow {what}: {}]",
            names("denied")
        );
    }
    if let Some(c) = v["delete_denied"].as_u64() {
        eprintln!("[agent-cli-x: kept {c} remote files that path rules don't allow deleting]");
    }
    if let Some(c) = v["skipped_symlinks"].as_u64() {
        eprintln!("[agent-cli-x: skipped {c} symlinks]");
    }
    if v["old_peer"] == true {
        eprintln!("[agent-cli-x: peer {peer} can't detect files changed on its side, so they may be overwritten; run `agent-cli-x upgrade {peer}`]");
    }
}

/// grep 普通输出：匹配行 `ws:path:line:text`，上下文行 `ws:path-line-text`，
/// 不连续的块之间用 `--` 分隔（与 rg / grep 相同）；-l 只输出路径，-c 输出 `ws:path:count`。
fn print_grep(v: &Value, mode: &str, context: bool, max: usize, json: bool, peer: &str) {
    if json {
        println!("{v}");
    } else {
        let ws = v["ws"].as_str().unwrap_or_default();
        let mut prev: Option<(&str, u64)> = None;
        for m in v["matches"].as_array().into_iter().flatten() {
            let path = m["path"].as_str().unwrap_or_default();
            match mode {
                "files" => println!("{ws}:{path}"),
                "count" => println!("{ws}:{path}:{}", m["count"]),
                _ => {
                    let line = m["line"].as_u64().unwrap_or(0);
                    if context && prev.is_some_and(|(p, l)| p != path || l + 1 != line) {
                        println!("--");
                    }
                    prev = Some((path, line));
                    let sep = if m["ctx"].as_bool() == Some(true) {
                        '-'
                    } else {
                        ':'
                    };
                    println!(
                        "{ws}:{path}{sep}{line}{sep}{}",
                        m["text"].as_str().unwrap_or_default()
                    );
                }
            }
        }
    }
    print_page_hint(
        v,
        max,
        if mode == "lines" { "matches" } else { "files" },
        peer,
    );
}

/// 读取 --edits 的 JSON 数组（文件或 `-` 表示 stdin），本地先校验形状，错误提示更直接。
fn parse_edits(f: &PathBuf) -> Result<Value> {
    let text = if f.as_os_str() == "-" {
        read_stdin()?
    } else {
        read_local_text(f)?
    };
    let v: Value = serde_json::from_str(&text)
        .map_err(|e| AppError::bad_request(format!("--edits is not valid JSON: {e}")))?;
    let ok = v.as_array().is_some_and(|a| {
        !a.is_empty()
            && a.iter().all(|e| {
                let has = |k: &str, alt: &str| e[k].is_string() || e[alt].is_string();
                has("old", "old_string") && has("new", "new_string")
            })
    });
    if !ok {
        return Err(AppError::bad_request(
            r#"--edits must be a non-empty JSON array like [{"old": "a", "new": "b", "all": false}]"#,
        ));
    }
    Ok(v)
}

fn print_operation(v: &Value, peer: &str, purge: bool) {
    let Some(op) = v["op_id"].as_str() else {
        return;
    };
    // 0.0.38 already issued opaque IDs for restricted operations, before
    // the server could explicitly report the caller's recovery permission.
    let legacy = v.get("can_rollback").is_none()
        && op.len() == 24
        && op.bytes().all(|b| b.is_ascii_hexdigit());
    if v["can_rollback"] == false || legacy {
        println!("  op_id={op} (recovery requires owner)");
    } else if purge {
        println!("  op_id={op} (undo: agent-cli-x rollback {peer} {op}; free space: agent-cli-x purge {peer} {op})");
    } else {
        println!("  op_id={op} (undo: agent-cli-x rollback {peer} {op})");
    }
}

fn print_write_result(v: &Value, json: bool, verb: &str) {
    if json {
        println!("{v}");
        return;
    }
    let mut extra = String::new();
    if let Some(n) = v["replacements"].as_u64() {
        extra = format!(
            ", {n} replacements, starting at line {}",
            v["line"].as_u64().unwrap_or(0)
        );
    } else if let Some(b) = v["bytes"].as_u64() {
        extra = format!(
            ", {b} bytes{}",
            if v["created"] == true {
                ", created"
            } else {
                ""
            }
        );
    }
    println!("{verb} {}{extra}", v["path"].as_str().unwrap_or_default());
    print_operation(v, "<peer>", false);
    println!("  sha256={}", v["sha256"].as_str().unwrap_or_default());
}

fn human_size(n: u64) -> String {
    match n {
        n if n >= 1 << 30 => format!("{:.1}G", n as f64 / (1u64 << 30) as f64),
        n if n >= 1 << 20 => format!("{:.1}M", n as f64 / (1u64 << 20) as f64),
        n if n >= 1 << 10 => format!("{:.1}K", n as f64 / 1024.0),
        n => format!("{n}B"),
    }
}

fn read_local_text(p: &PathBuf) -> Result<String> {
    let bytes = std::fs::read(p)
        .map_err(|e| AppError::io(format!("Failed to read local file {}: {e}", p.display())))?;
    String::from_utf8(bytes)
        .map_err(|_| AppError::bad_request(format!("{} is not UTF-8 text", p.display())))
}

fn read_stdin() -> Result<String> {
    let mut stdin = std::io::stdin();
    if stdin.is_terminal() {
        return Err(AppError::bad_request(
            "Provide content via --content, --from or a pipe",
        ));
    }
    let mut s = String::new();
    stdin
        .read_to_string(&mut s)
        .map_err(|e| AppError::bad_request(format!("stdin is not UTF-8 text: {e}")))?;
    Ok(s)
}

fn text_arg(inline: Option<String>, file: Option<PathBuf>, name: &str) -> Result<String> {
    match (inline, file) {
        (Some(s), _) => Ok(s),
        (None, Some(f)) => read_local_text(&f),
        (None, None) => Err(AppError::bad_request(format!("Missing {name}"))),
    }
}

#[cfg(test)]
mod output_compat_tests {
    use super::*;

    #[test]
    fn pairing_skips_local_addresses_before_handshake() {
        let local = [
            "172.18.0.1".parse().unwrap(),
            "192.168.10.93".parse().unwrap(),
            "127.0.0.1".parse().unwrap(),
        ];
        let select = |host: &str, fallback| {
            pairing_addresses(config::normalize_addr(host), fallback, &local)
        };
        for fallback in [None, Some("172.18.0.1"), Some("192.168.10.93,172.18.0.1")] {
            let err = select("172.18.0.1:47821", fallback).unwrap_err();
            assert_eq!(err.exit_code(), 110);
            assert!(err.message.contains("this machine") && err.message.contains("hub://"));
        }
        assert_eq!(
            select("172.18.0.1:49000", Some("10.0.0.5,192.168.10.93,10.0.0.6")).unwrap(),
            ("10.0.0.5:49000".into(), vec!["10.0.0.6:49000".into()])
        );
        for addr in ["hub://", "127.0.0.1:9000", "example.org:443"] {
            assert_eq!(select(addr, None).unwrap(), (addr.into(), vec![]));
        }
        assert!(select("peer-ip.invalid:47821", None).is_err());
        assert!(select("172.18.0.1", Some("bad")).is_err());
    }

    #[test]
    fn pairing_invitation_preserves_port_and_fixed_listeners() {
        let fixed = "192.168.50.20:49000";
        let (legacy, others) = pair_command("demo", fixed, "-", "fp");
        assert!(others.is_empty() && !legacy.contains("--fallback"));
        let cmd = format_pair_command(
            "demo",
            fixed,
            "-",
            "fp",
            &["192.168.60.30".into(), "172.16.5.40".into()],
        );
        assert_eq!(
            cmd,
            format!("{legacy} --fallback 192.168.60.30,172.16.5.40")
        );
        assert!(Cli::try_parse_from(cmd.split_whitespace()).is_ok());
        assert_eq!(
            pairing_fallbacks(fixed, Some("192.168.50.20,172.16.5.40,172.16.5.40")).unwrap(),
            ["172.16.5.40:49000"]
        );
        assert!(pairing_fallbacks("hub://", Some("192.168.50.20")).is_err());
        assert_eq!(
            pairing_fingerprint(fixed, None, true)
                .unwrap_err()
                .exit_code(),
            106
        );
    }

    #[test]
    fn grouped_help_lists_every_public_command_once() {
        use clap::CommandFactory;
        let mut cmd = Cli::command();
        cmd.build();
        let help = cmd.render_long_help().to_string();
        let groups = help
            .split_once("Common commands:")
            .unwrap()
            .1
            .split_once("Options:")
            .unwrap()
            .0;
        let mut listed = groups
            .lines()
            .filter(|line| line.starts_with("  "))
            .flat_map(|line| line.split_whitespace().skip(1))
            .collect::<Vec<_>>();
        let mut expected = cmd
            .get_subcommands()
            .filter(|c| !c.is_hide_set())
            .map(|c| c.get_name())
            .collect::<Vec<_>>();
        listed.sort_unstable();
        expected.sort_unstable();
        assert_eq!(listed, expected);
        assert!(help.find("exec").unwrap() < help.find("init").unwrap());
    }

    #[test]
    fn short_help_is_an_index_and_long_help_explains_choices() {
        use clap::CommandFactory;
        let mut cmd = Cli::command();
        let short = cmd.render_help().to_string();
        let long = cmd.render_long_help().to_string();
        assert!(short.contains("Common commands:"));
        assert!(!short.contains("Choose by task:"));
        assert!(long.contains("Choose by task:"));
        assert!(long.contains("job logs B ID --follow"));
        assert!(long.contains("sync --dry-run"));
    }

    #[test]
    fn job_list_keeps_limit_and_accepts_max() {
        for flag in ["--limit", "--max"] {
            let cli = Cli::try_parse_from(["agent-cli-x", "job", "list", "b", flag, "7"]).unwrap();
            assert!(matches!(cli.cmd, Cmd::Job(JobCmd::List { limit: 7, .. })));
        }
    }

    #[test]
    fn skill_version_matches_package() {
        let v = env!("CARGO_PKG_VERSION");
        assert!(
            SKILL.contains(&format!("  version: \"{v}\"\n"))
                && SKILL.contains(&format!("Skill version {v};")),
            "发版时同步更新 SKILL.md 的 metadata.version 与正文版本号"
        );
    }

    #[test]
    fn old_read_responses_progress_without_looping_on_empty_windows() {
        assert_eq!(
            next_read_start(&json!({"start": 1, "end": 2000, "total_lines": 2500})),
            Some(2001)
        );
        assert_eq!(
            next_read_start(&json!({"start": 1, "end": 0, "truncated": true})),
            None
        );
        assert_eq!(
            next_read_start(&json!({"start": 1, "end": 2, "truncated": true, "next_start": null})),
            None
        );
        assert_eq!(next_read_start(&json!({"next_start": 42})), Some(42));
    }

    #[test]
    fn old_peers_cannot_silently_repeat_the_first_page() {
        let old = json!({"entries": [], "truncated": true});
        assert!(check_pagination_support(&old, 0, false, "b").is_ok());
        assert_eq!(
            check_pagination_support(&old, 10, false, "b")
                .unwrap_err()
                .exit_code(),
            110
        );
        assert!(check_pagination_support(&old, 0, true, "b").is_err());
        assert!(check_pagination_support(&json!({"next_offset": null}), 10, false, "b").is_ok());
    }
}
