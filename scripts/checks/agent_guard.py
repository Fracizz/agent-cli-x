"""Review common agent tool calls without executing commands or recording input."""

import json
import re
import shlex
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
GENERATED = {
    ROOT / "Cargo.lock": "Use Cargo to update the lockfile.",
    ROOT / "desktop/go.sum": "Run go mod tidy in desktop/.",
    ROOT / "desktop/resources/icon.png": "Run go run ./tools/genicon in desktop/.",
    ROOT / "desktop/resources/tray.png": "Run go run ./tools/genicon in desktop/.",
}
FORCE = "Use a fast-forward push or publish a new branch."
VERIFY = "Run Git with verification enabled and fix any failing check."
PROCESS = "Verify ownership and target one specific positive PID."
PATCH_PATH = re.compile(r"^\*\*\* (?:Add File|Delete File|Update File|Move to): (.+)$", re.M)


def generated(path, cwd):
    return GENERATED.get((cwd / path.replace("\\", "/")).resolve())


def program(word):
    return word.replace("\\", "/").split("/")[-1].lower().removesuffix(".exe")


def check_git(args, cwd):
    # Skip Git's global options, including options whose values can look like verbs.
    while args and args[0].startswith("-"):
        if args[0] == "-C" and len(args) > 1:
            cwd = (cwd / args[1]).resolve()
        takes_value = args[0] in ("-C", "-c", "--git-dir", "--work-tree", "--namespace", "--config-env")
        args = args[2:] if takes_value else args[1:]
    if not args or not cwd.is_relative_to(ROOT):
        return
    verb, *rest = args
    options = []
    tokens = iter(rest)
    for option in tokens:
        if option == "--":
            break
        if verb in ("commit", "merge") and option in ("-m", "--message", "-F", "--file"):
            next(tokens, None)
        else:
            options.append(option)
    if "--no-verify" in options:
        return VERIFY
    if verb == "commit" and any(re.match("-[aqsv]*n", a) for a in options):
        return VERIFY
    if verb == "push" and any(
        a.startswith("+") or a.split("=")[0] in ("--force", "--force-with-lease", "--mirror")
        or re.fullmatch("-[A-Za-z]*f[A-Za-z]*", a) for a in rest
    ):
        return FORCE


def check_process(cmd, args):
    if cmd in ("pkill", "killall"):
        if not any(a in ("-0", "--help", "--version") for a in args):
            return PROCESS
    elif cmd == "kill":
        if args[:1] in (["-0"], ["-l"], ["-L"], ["--help"]):
            return
        if args and args[0] in ("-s", "-n"):
            args = args[2:]
        elif args and re.fullmatch(r"-\w+", args[0]):
            args = args[1:]
        if args[:1] == ["--"]:
            args = args[1:]
        if len(args) != 1 or not re.fullmatch("[1-9][0-9]*", args[0]):
            return PROCESS
    elif cmd in ("taskkill", "stop-process", "spps"):
        flags = [a.lower() for a in args]
        if cmd == "taskkill":
            flags = [a for a in flags if a not in ("/f", "-f")]
            if flags[:1] not in (["/pid"], ["-pid"]):
                return PROCESS
        else:
            flags = [a for a in flags if a not in ("-force", "-passthru")]
        if flags[:1] in (["/pid"], ["-pid"], ["-id"]):
            flags = flags[1:]
        if len(flags) != 1 or not re.fullmatch("[1-9][0-9]*", flags[0]):
            return PROCESS


def check_words(words, cwd, depth):
    # A redirection can also be a standalone command that truncates a file.
    command = []
    tokens = iter(words)
    for word in tokens:
        if word in (">", ">>", ">|", "&>", "&>>"):
            reason = generated(next(tokens, ""), cwd)
            if reason:
                return reason
        elif word == ">&":
            next(tokens, None)
        else:
            command.append(word)
    words = command
    while words and (words[0] in ("sudo", "env", "command", "exec", "xargs", "builtin",
                                  "then", "do", "if", "!") or re.match(r"^\w+=", words[0])):
        words = words[1:]
    if not words:
        return
    cmd, args = program(words[0]), words[1:]
    if cmd == "git":
        return check_git(args, cwd)
    if cmd in ("bash", "sh", "zsh", "dash", "pwsh", "powershell", "cmd"):
        for i, arg in enumerate(args[:-1]):
            if arg.lower() in ("-c", "-lc", "-command", "/c"):
                return check_shell(args[i + 1], cwd, depth + 1)
    if cmd in ("cp", "copy", "install"):
        args = args[-1:]
    elif cmd == "sed":
        if not any(a.startswith(("-i", "--in-place")) for a in args):
            return
    elif cmd not in ("mv", "tee", "touch", "truncate", "rm", "del", "set-content", "add-content",
                     "out-file", "remove-item", "copy-item", "move-item"):
        if cwd.is_relative_to(ROOT):
            return check_process(cmd, args)
        return
    for arg in args:
        reason = generated(arg, cwd)
        if reason:
            return reason


def check_shell(command, cwd, depth=0):
    # A small lexer keeps quoted examples and commit messages out of command matching.
    if depth > 5:
        return "Simplify the nested shell command for review."
    if "*** Begin Patch" in command:
        reason = check_patch(command, cwd)
        if reason:
            return reason
    command = re.sub(r"(?<!\S)\d+(?=>)", "", command.replace("\\\n", ""))
    lexer = shlex.shlex(command, posix=True, punctuation_chars=";&|()<>\n")
    lexer.whitespace = " \t\r"
    lexer.whitespace_split = True
    lexer.commenters = ""
    if "\\" in command and re.search(r"\b(?:desktop|resources)\\", command):
        lexer.escape = ""
    words = []
    try:
        for token in lexer:
            if re.fullmatch(r"[;&|()\n]+", token):
                reason = check_words(words, cwd, depth)
                if reason:
                    return reason
                if len(words) == 2 and words[0] in ("cd", "pushd"):
                    cwd = (cwd / words[1]).resolve()
                words = []
            else:
                words.append(token)
    except ValueError:
        # A PowerShell command or a here-document may not follow shell quoting.
        pass
    return check_words(words, cwd, depth)


def check_patch(patch, cwd):
    for path in PATCH_PATH.findall(patch):
        reason = generated(path.strip(), cwd)
        if reason:
            return reason


def review(event):
    data = event["tool_input"]
    cwd = Path(event.get("cwd") or Path.cwd())
    cwd = (cwd / (data.get("workdir") or data.get("dir_path") or ".")).resolve()
    tool = event["tool_name"]
    if tool == "apply_patch":
        return check_patch(data["command"], cwd)
    if tool in ("Bash", "PowerShell", "run_shell_command"):
        return check_shell(data["command"], cwd)
    if tool in ("Edit", "Write", "MultiEdit", "write_file", "replace"):
        return generated(data["file_path"], cwd)


def main():
    try:
        event = json.load(sys.stdin)
        if not isinstance(event, dict) or not isinstance(event.get("tool_input"), dict):
            raise ValueError
        reason = review(event)
    except (AttributeError, KeyError, TypeError, ValueError, OSError, RuntimeError):
        print("Cannot review tool input. Check the project hook configuration.", file=sys.stderr)
        sys.exit(2)
    if event.get("hook_event_name") == "BeforeTool":
        print(json.dumps({"decision": "deny", "reason": reason} if reason else {}))
    elif reason:
        print(json.dumps({"hookSpecificOutput": {
            "hookEventName": "PreToolUse", "permissionDecision": "deny",
            "permissionDecisionReason": reason,
        }}))


if __name__ == "__main__":
    main()
