//! Heuristics for direct local path operands. The OS sandbox is still required
//! to isolate arbitrary programs, generated paths and pre-existing scripts.
use super::{Check, Diagnostic, Hit, Shell};
use regex::Regex;
use std::{borrow::Cow, sync::LazyLock};

// Match both workspace-relative file API paths and shell operands. Keep
// project templates (.env.example), build caches and skill docs available.
pub(in crate::server) const CREDENTIAL_PATHS: &[&str] = &[
    ".ssh",
    ".sshctl",
    ".cargo/bin/sshctl",
    ".codex/skills/sshctl/bin/sshctl",
    ".codex/skills/sshctl/bin/sshctl-linux-amd64",
    ".gnupg",
    ".aws",
    ".azure",
    ".kube",
    ".config/gcloud",
    ".agent-cli-x",
    ".env",
    ".env.local",
    ".env.prod",
    ".env.staging",
    ".env.production",
    ".env.production.local",
    ".env.development.local",
    ".env.test.local",
    ".netrc",
    ".git-credentials",
    ".config/git/credentials",
    ".config/gh/hosts.yml",
    ".config/glab-cli/config.yml",
    ".config/nempanel/smoke.env",
    ".config/nempanel/smoke-default.env",
    ".docker/config.json",
    ".cargo/credentials",
    ".cargo/credentials.toml",
    ".npmrc",
    ".pypirc",
    ".codex/auth.json",
    ".bashrc",
    ".profile",
    ".zshrc",
    ".bash_history",
    ".zsh_history",
    ".python_history",
    ".mozilla",
    "User Data",
];

// Exempt the executable in command position only. A file operand referring
// to the same wrapper must remain private. Keep the rest of the line intact
// for remote payload detection, substitutions and local redirections.
pub(super) fn invocation(s: &str) -> Cow<'_, str> {
    static SSHCTL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?x)^(?:env\s+-u\s+SSHCTL_MASTER_PASSWORD\s+)?
        ["']?(?:(?:/root|~|\$HOME|\$\{HOME\})/
        (?:\.cargo/bin|\.sshctl/bin|\.(?:codex|agents|cursor|claude)/skills/sshctl/bin)/)?
        sshctl(?:-linux-(?:amd64|arm64))?["']?(?:\s+|$)"#,
        )
        .unwrap()
    });
    static CONFIG: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?x)^sshctl\s+((?:(?:--secure|--json)\s+)*)(?:-c\s+|--config(?:\s+|=))
        ["']?(?:/root|~|\$HOME|\$\{HOME\})/\.sshctl/servers\.json["']?(?:\s+|$)"#,
        )
        .unwrap()
    });
    static TOOL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?x)^["']?(?:/root|~|\$HOME|\$\{HOME\})/\.cargo/bin/
        (cargo|rustc|rustfmt|rustup|clippy-driver)["']?(?:\s+|$)"#,
        )
        .unwrap()
    });
    // A fixed config argument selects the wrapper's own inventory. Do not
    // exempt an arbitrary assignment, path or subsequent shell operation.
    let s = s
        .strip_prefix("SSHCTL_CONFIG=/root/.sshctl/servers.json ")
        .unwrap_or(s)
        .trim_start();
    if let Some(m) = SSHCTL.find(s) {
        let name = format!("sshctl {}", &s[m.end()..]);
        return Cow::Owned(CONFIG.replace(&name, "sshctl $1").into_owned());
    }
    TOOL.replace(s, "$1 ")
}

// Only recognize literal project exclusions in a known option prefix. An
// unknown flag could consume the next word as a filename or a command. Leave
// the original command intact for every other guard and for execution.
pub(super) fn check_command(s: &str, shell: Shell) -> Check<()> {
    if !matches!(shell, Shell::Sh | Shell::Bash) || !s.contains(".env") {
        return check(s);
    }
    // In non-cone mode a single-quoted negative pattern excludes a path.
    // Match the entire argument list so a redirect, substitution or later
    // positive pattern still receives the normal path checks.
    static SPARSE_EXCLUSIONS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"^git[ \t]+sparse-checkout[ \t]+set[ \t]+--no-cone",
            r"(?:[ \t]+'/\*')?",
            r"(?:[ \t]+'!(?:\*\.[a-zA-Z0-9]+|(?:(?:[a-zA-Z0-9_][a-zA-Z0-9_.-]*|\*\*)/)*\.env)')+[ \t]*$",
        ))
        .unwrap()
    });
    if SPARSE_EXCLUSIONS.is_match(s) {
        return Ok(());
    }
    static TAR: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^-(?:[cvzjJ]+|(?:[cvzjJ]*f|C)[ \t]+(?:-|[a-zA-Z0-9_./][a-zA-Z0-9_./-]*))(?:[ \t]+|$)",
        )
        .unwrap()
    });
    static RSYNC: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?:-[avzrhlnqP]+|--dry-run|--delete)(?:[ \t]+|$)").unwrap());
    static GREP: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^-[rRniclIF]+(?:[ \t]+|$)").unwrap());
    static RG: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^-(?:[nilFu]+|-files|-hidden)(?:[ \t]+|$)").unwrap());
    static EXCLUDE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"^--exclude=(?:'[\w./-]+'|"[\w./-]+"|[\w./-]+)(?:[ \t]+|$)"#).unwrap()
    });
    static GLOB: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?:-g[ \t]+|--glob=)'![\w./-]+'(?:[ \t]+|$)").unwrap());
    static PROJECT_ENV: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"[=!]['"]?(?:\./)?(?:[a-zA-Z0-9_][a-zA-Z0-9_.-]*/)*\.env['"]?[ \t]*$"#)
            .unwrap()
    });
    let Some((tool, mut rest)) = s.split_once([' ', '\t']) else {
        return check(s);
    };
    let (flag, exclusion) = match tool {
        "tar" => (&TAR, &EXCLUDE),
        "rsync" => (&RSYNC, &EXCLUDE),
        "grep" => (&GREP, &EXCLUDE),
        "rg" => (&RG, &GLOB),
        _ => return check(s),
    };
    rest = rest.trim_start_matches([' ', '\t']);
    let mut filtered = String::from(tool);
    filtered.push(' ');
    while let Some(m) = flag.find(rest).or_else(|| exclusion.find(rest)) {
        if PROJECT_ENV.is_match(m.as_str()) {
            filtered.push_str("excluded ");
        } else {
            filtered.push_str(m.as_str());
        }
        rest = &rest[m.end()..];
    }
    filtered.push_str(rest);
    check(&filtered).map_err(|hit| hit.before_prefix_change(s, &filtered))
}

pub(super) fn check(s: &str) -> Check<()> {
    static PRIVATE: LazyLock<Regex> = LazyLock::new(|| {
        let names = CREDENTIAL_PATHS
            .iter()
            .map(|p| regex::escape(p))
            .collect::<Vec<_>>()
            .join("|");
        Regex::new(&format!(
            r#"(?i)(?:^|[/\s"'=<>:,(])(?:{names})(?:$|[/\s"'<>:;),|&*?])"#
        ))
        .unwrap()
    });
    static LOCAL_ACCESS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?ix)
        (?:^|[\s"'=:<>,(])(?:(?:/+|(?:\.\./+)+)(?:(?:\.|\.\.)/+)*root|~(?:root)?|\$(?:HOME|\{HOME\}|env:USERPROFILE)|%USERPROFILE%)(?:$|[/\s"'<>:;),|&*?])
        |(?:^|[;("'])\s*(?:cd|pushd|set-location)\s*(?:--\s*)?(?:$|[;)]|["']$)
        |(?:^|[\s"'=<(])/(?:home|Users)/?(?:$|[\s"';)])
        |(?:^|[\s"'=<(])/(?:home|Users)/[^/\s]+/\.
        |\$(?:\{)?(?:SSHCTL_CONFIG|SSHCTL_MASTER_PASSWORD|GIT_ASKPASS|SSH_ASKPASS|GITHUB_TOKEN|GITLAB_TOKEN)\b
        |\b(?:os\.path\.expanduser|expanduser)\(\s*["']~
        |\b(?:Path\.home|os\.homedir|os\.UserHomeDir)\s*\(\s*\)
        |/(?:etc/(?:shadow|gshadow|sudoers)|proc/(?:self|thread-self|\d+)/(?:environ|root|fd|mem)|run/(?:secrets|docker\.sock))\b
        |(?:^|[\s"'/])sshctl(?:\.exe)?\s+(?:(?:--[\w-]+(?:=\S+)?|(?:-c|--config)\s+\S+)\s+)*(?:add|import|init|migrate|backup|install)\b
        |(?:^|\s)git\s+(?:credential(?:-\w+)?\s+(?:fill|get|approve|reject|store|erase)|config\s+--global\b)
        "#).unwrap()
    });
    // A plain, single-quoted search pattern is data. Check every path
    // operand, including the file argument immediately after that pattern.
    static SEARCH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:rg|[ef]?grep|git\s+grep)\s+'[^'\r\n]*'(?:\s+|$)").unwrap()
    });
    let start = SEARCH.find(s).map_or(0, |pattern| pattern.end());
    let s = &s[start..];
    let path = s.replace('\\', "/");
    for (pattern, rule, snippet) in [
        (&*PRIVATE, "credential_path", "[credential path]"),
        (
            &*LOCAL_ACCESS,
            "local_access",
            "[home or credential access]",
        ),
    ] {
        if let Some(m) = pattern.find(&path) {
            return Err(Hit::new(
                "local home or credential access",
                rule,
                snippet,
                start + Hit::token_start(m),
            ));
        }
    }
    Ok(())
}

pub(in crate::server) fn environment(key: &str, value: &str) -> Result<(), Diagnostic> {
    if key == "SSHCTL_CONFIG" && value == "/root/.sshctl/servers.json" {
        return Ok(());
    }
    check(value).map_err(|hit| hit.locate("environment", value))
}
