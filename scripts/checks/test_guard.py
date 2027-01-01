"""Exercise the repository hook with inert inputs, including each client's wire format."""

import json
import os
import re
import subprocess
import sys
import unittest

from agent_guard import FORCE, GENERATED, PROCESS, ROOT, VERIFY, review


class GuardTests(unittest.TestCase):
    def check_commands(self, reason, commands):
        for command in commands:
            with self.subTest(command=command):
                event = {"cwd": str(ROOT), "tool_name": "Bash", "tool_input": {"command": command}}
                self.assertEqual(review(event), reason)

    def test_history(self):
        self.check_commands(FORCE, [
            "git push -f origin main", "git push --force-with-lease=main:abc",
            "git -C desktop push origin +HEAD:main", "git push --mirror",
            "git status && git push --force", "git fetch\ngit push -uf origin topic",
            "env LANG=C git -c color.ui=false push --force",
            "bash -lc 'git push -f'", "git.exe push --force-with-lease",
        ])
        self.check_commands(VERIFY, [
            "git push --no-verify", "git commit -n -m msg", "git commit -anm msg",
            "git commit --no-verify", "git merge --no-verify topic",
        ])

    def test_process(self):
        self.check_commands(PROCESS, [
            "pkill -f server", "sudo killall node", "kill -9 -1", "kill -- -30",
            "kill 0", "kill 23 24", "ps aux | xargs kill", "kill $(pgrep cargo)",
            "taskkill.exe /F /IM app.exe", "Stop-Process -Name go",
            "Stop-Process -Id 12,13", "taskkill /PID 123 /T",
        ])

    def test_shell_writes(self):
        self.check_commands(GENERATED[ROOT / "Cargo.lock"], [
            "echo x >Cargo.lock", "sed -i s/x/y/ ./Cargo.lock", "> Cargo.lock",
            "cat <<EOF > Cargo.lock\nnew\nEOF", "echo error 2>Cargo.lock",
            "cat data | tee -a Cargo.lock", "cp source Cargo.lock", "mv Cargo.lock backup",
            "cd desktop && echo x >> ../Cargo.lock", "rm Cargo.lock",
        ])
        self.check_commands(GENERATED[ROOT / "desktop/go.sum"], [
            "cd desktop && touch go.sum", r"Set-Content .\desktop\go.sum test",
            "echo x > 'desktop/go.sum'",
        ])

    def test_edits(self):
        for path, reason in GENERATED.items():
            relative = path.relative_to(ROOT)
            for tool in ("Edit", "Write", "MultiEdit", "write_file", "replace"):
                with self.subTest(path=path, tool=tool):
                    self.assertEqual(review({"tool_name": tool, "cwd": str(ROOT),
                                             "tool_input": {"file_path": str(path)}}), reason)
            for operation in ("Add File", "Update File", "Delete File", "Move to"):
                patch = f"*** Begin Patch\n*** Update File: ok\n*** {operation}: {relative}\n*** End Patch"
                self.assertEqual(review({"tool_name": "apply_patch", "cwd": str(ROOT),
                                         "tool_input": {"command": patch}}), reason)

    def test_normal_work(self):
        self.check_commands(None, [
            "git push origin main", "git push -n", "git commit -m 'git push --force'",
            "git commit -m '--no-verify'", "kill -TERM 123 2>/dev/null",
            "git commit -m 'fix --no-verify handling'", "git add --force file",
            "git diff -- Cargo.lock", "git -C .. push --force", "cat Cargo.lock",
            "echo 'pkill -f app'", "find . -name Cargo.lock", "cargo update -p ring",
            "cd desktop && go mod tidy && go run ./tools/genicon", "cp Cargo.lock backup",
            "kill -0 12", "kill -TERM 123", "kill -s TERM 123", "kill -- 123",
            "Stop-Process -Id 45 -Force", "taskkill /PID 23 /F", "pkill -0 node",
            "echo data > docs/Cargo.lock", "echo text > ../Cargo.lock",
        ])
        for path in ("docs/development.md", "desktop/tools/genicon/main.go", "../Cargo.lock"):
            self.assertIsNone(review({"tool_name": "Edit", "cwd": str(ROOT),
                                      "tool_input": {"file_path": path}}))

    @unittest.skipIf(sys.platform == "win32", "POSIX hook launchers run on Linux CI")
    def test_configured_hooks(self):
        for config, tools in [
            (".codex/hooks.json", ["Bash", "apply_patch"]),
            (".claude/settings.json", ["Bash", "PowerShell", "Write", "Edit", "MultiEdit"]),
            (".gemini/settings.json", ["run_shell_command", "write_file", "replace"]),
        ]:
            gemini = config.startswith(".gemini")
            name = "BeforeTool" if gemini else "PreToolUse"
            group, = json.loads((ROOT / config).read_text())["hooks"][name]
            handler, = group["hooks"]
            self.assertFalse(re.search(group["matcher"], "Read"))
            for tool in tools:
                for denied in (True, False):
                    with self.subTest(config=config, tool=tool, denied=denied):
                        self.assertRegex(tool, group["matcher"])
                        path = "go.sum" if denied else "go.mod"
                        command = "git push --no-verify" if denied else "git push"
                        if tool == "apply_patch":
                            command = f"*** Begin Patch\n*** Update File: {path}\n*** End Patch"
                        event = {"hook_event_name": name, "tool_name": tool,
                                 "cwd": str(ROOT / "desktop"),
                                 "tool_input": {"command": command, "file_path": path}}
                        # Only the versioned launcher runs. Tool commands are stdin data.
                        result = subprocess.run(
                            handler["command"], shell=True, cwd=ROOT / "desktop",
                            env=dict(os.environ, CLAUDE_PROJECT_DIR=str(ROOT), GEMINI_PROJECT_DIR=str(ROOT)),
                            input=json.dumps(event), capture_output=True, text=True, timeout=10, check=True,
                        )
                        self.assertEqual(result.stderr, "")
                        if not denied:
                            self.assertEqual(result.stdout.strip(), "{}" if gemini else "")
                            continue
                        output = json.loads(result.stdout)
                        if gemini:
                            self.assertEqual(output["decision"], "deny")
                            self.assertTrue(output["reason"])
                        else:
                            payload = output["hookSpecificOutput"]
                            self.assertEqual(payload["hookEventName"], name)
                            self.assertEqual(payload["permissionDecision"], "deny")
                            self.assertTrue(payload["permissionDecisionReason"])


if __name__ == "__main__":
    unittest.main()
