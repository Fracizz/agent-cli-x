#!/usr/bin/env python3
"""从 CHANGELOG.md 与 CHANGELOG.zh-CN.md 生成中英文发布说明。

用法：release_notes.py <tag> [输出文件]；任一语言缺少该版本条目时退出码 1。
"""
import sys
from pathlib import Path


def section(path: str, version: str) -> str | None:
    text = Path(path).read_text(encoding="utf-8") if Path(path).exists() else ""
    heading = f"\n## {version}\n"
    if heading not in text:
        return None
    return text.split(heading, 1)[1].split("\n## ", 1)[0].strip()


def main() -> int:
    tag = sys.argv[1]
    version = tag.removeprefix("v")
    en = section("CHANGELOG.md", version)
    zh = section("CHANGELOG.zh-CN.md", version)
    missing = [f for f, s in (("CHANGELOG.md", en), ("CHANGELOG.zh-CN.md", zh)) if not s]
    if missing:
        print(f"missing '## {version}' in: {', '.join(missing)}", file=sys.stderr)
        return 1
    linux = f"agent-cli-x-{tag}-x86_64-linux-musl.tar.gz"
    linux_arm = f"agent-cli-x-{tag}-aarch64-linux-musl.tar.gz"
    desktop = f"agent-cli-x-desktop-{tag}-x86_64-windows.exe"
    win = f"agent-cli-x-{tag}-x86_64-windows-msvc.zip"
    mac_arm = f"agent-cli-x-{tag}-aarch64-macos.tar.gz"
    mac_x64 = f"agent-cli-x-{tag}-x86_64-macos.tar.gz"
    notes = f"""## 中文

{zh}

**下载：**

- `{linux}` — Linux x86_64，静态链接。
- `{linux_arm}` — Linux ARM64，静态链接。
- `{win}` — Windows x86_64 命令行版。
- `{desktop}` — Windows x86_64 桌面版，内嵌 CLI，直接运行。
- `{mac_arm}` — macOS（Apple 芯片）。
- `{mac_x64}` — macOS（Intel）。

使用命令行版时，解压后把 `agent-cli-x`（Windows 上为 `agent-cli-x.exe`）放到 `PATH` 中。优先使用当地可信镜像，下载后用本发布页上的 `.sha256` 校验。已安装的机器可用 `agent-cli-x self-update` 从 GitHub 更新。参见[安装说明](https://github.com/Fracizz/agent-cli-x/blob/{tag}/README.zh-CN.md#快速开始)。

## English

{en}

**Downloads:**

- `{linux}` — Linux x86_64, statically linked.
- `{linux_arm}` — Linux ARM64, statically linked.
- `{win}` — Windows x86_64 CLI.
- `{desktop}` — Portable Windows x86_64 desktop app with the CLI built in.
- `{mac_arm}` — macOS, Apple silicon.
- `{mac_x64}` — macOS, Intel.

For the CLI, unpack the archive and put `agent-cli-x` (`agent-cli-x.exe` on Windows) on your `PATH`. Prefer a trusted regional mirror and verify the download against the `.sha256` on this release page. Run `agent-cli-x self-update` to update an existing installation from GitHub. See the [installation guide](https://github.com/Fracizz/agent-cli-x/blob/{tag}/README.md#quick-start).
"""
    if len(sys.argv) > 2:
        Path(sys.argv[2]).write_text(notes, encoding="utf-8", newline="\n")
    else:
        sys.stdout.reconfigure(encoding="utf-8")
        sys.stdout.write(notes)
    return 0


if __name__ == "__main__":
    sys.exit(main())
