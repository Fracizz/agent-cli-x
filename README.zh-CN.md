<div align="center">

# agent-cli-x

### 一个 AI 助手，用上你所有的机器。

**在 Linux 服务器上编译，在 Windows 主机上打包，在测试机上查数据库，都在你正开着的 Claude Code 或 Codex 会话里完成。**<br>
每台机器只放一个小巧的二进制文件。输出先精简再交给模型，文件改错了可以撤销。

[![Release](https://img.shields.io/github/v/release/Fracizz/agent-cli-x?label=release&color=111111)](https://github.com/Fracizz/agent-cli-x/releases/latest) [![CI](https://github.com/Fracizz/agent-cli-x/actions/workflows/ci.yml/badge.svg?branch=master)](https://github.com/Fracizz/agent-cli-x/actions/workflows/ci.yml) [![License](https://img.shields.io/badge/license-MIT-111111)](LICENSE) ![Windows](https://img.shields.io/badge/Windows-x64-0078D4) ![Linux](https://img.shields.io/badge/Linux-x64%20%7C%20ARM64-FCC624)

**[下载](https://github.com/Fracizz/agent-cli-x/releases/latest)** &nbsp;·&nbsp; **[快速开始](#快速开始)** &nbsp;·&nbsp; **[使用参考](docs/reference.zh-CN.md)** &nbsp;·&nbsp; **[Agent Skill](skills/agent-cli-x/SKILL.md)** &nbsp;·&nbsp; **[更新日志](CHANGELOG.zh-CN.md)** &nbsp;·&nbsp; [English](README.md) · **简体中文**

<br>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/img/architecture-zh-dark.svg">
  <img src="docs/img/architecture-zh-light.svg" width="900" alt="你电脑上的 Claude Code、Codex 或任意 Shell 调用 agent-cli-x，经固定指纹的 TLS 把命令发到其他机器，再带回精简后的输出和退出码。">
</picture>

</div>

<br>

## agent-cli-x 适合你吗？

AI 助手运行在一台机器上，项目却常常要用到另一台。让助手直接用 SSH 也可以，但多层引号容易写错，一次构建日志就可能占满上下文，Windows 和 Linux 主机还得用两套办法。agent-cli-x 是专门给 AI 助手用的远程命令行：

- **输出不撑爆上下文**：日志、文件读取和列表默认都有上限，并说明怎么取其余内容。命令打印了 5000 行，只返回头尾各 100 行，完整日志保存在你的电脑上。
- **少走弯路**：退出码稳定，报错直接给出下一条可执行的命令；`exec --script` 发送本地脚本文件，不用处理多层引号。
- **Windows、Linux 和 macOS 一个用法**：命令相同，`工作区:路径` 写法也相同，Windows 主机不用装 SSH 服务。
- **改错了能撤销**：写入、编辑、上传和删除都会返回操作 ID，用 `rollback` 恢复。

如果你的 AI 助手需要操作它所在机器以外的机器，它就适合你。如果所有工作都在一台机器上完成，就不需要它；如果只是自己手动登录服务器，SSH 就够了。

它**不是沙箱**：`exec` 拥有启动 `serve` 的用户的全部权限。请只用在自己管理的机器和可信网络上。

## 实际效果

`build-01` 上有个测试没通过，助手找到代码、改好，再跑一遍：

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

## 快速开始

**1 · 安装**。两台机器都要装：AI 助手所在的机器，和它要操作的机器。

Linux（x64 或 ARM64，静态链接）：

```bash
R=https://github.com/Fracizz/agent-cli-x/releases
V=$(curl -fsSI $R/latest | tr -d '\r' | sed -n 's#^[Ll]ocation: .*/tag/##p')
mkdir -p ~/.local/bin
curl -fsSL "$R/download/$V/agent-cli-x-$V-$(uname -m)-linux-musl.tar.gz" | tar xz -C ~/.local/bin
```

macOS（Apple 芯片或 Intel）：

```bash
R=https://github.com/Fracizz/agent-cli-x/releases
V=$(curl -fsSI $R/latest | tr -d '\r' | sed -n 's#^[Ll]ocation: .*/tag/##p')
mkdir -p ~/.local/bin
curl -fsSL "$R/download/$V/agent-cli-x-$V-$(uname -m | sed 's/arm64/aarch64/')-macos.tar.gz" | tar xz -C ~/.local/bin
```

Windows（x64）：从[发布页](https://github.com/Fracizz/agent-cli-x/releases/latest)下载 zip，把 `agent-cli-x.exe` 放进 `PATH` 里的目录。

<sub>每个压缩包旁都有对应的 `.sha256` 校验文件。装有 Rust 1.88 或更新版本时，也可以 `cargo install --git https://github.com/Fracizz/agent-cli-x`。以后用 `agent-cli-x self-update` 更新本机。</sub>

**2 · 开放项目目录**。在项目所在的机器上，用平时跑构建的用户执行：

```bash
agent-cli-x init --name build-01 --workspace proj=/home/me/proj
agent-cli-x serve                  # 在后台运行
agent-cli-x token add my-laptop    # 打印配对命令
```

<sub>Windows 上写成 `--workspace proj=D:/code/proj`。`C:` 盘默认只读，项目在 C 盘时，`init` 不加 `--workspace`，再执行 `agent-cli-x workspace add proj C:/code/proj --allow rcud`。默认端口是 47821；如果 `serve` 提示缺少防火墙规则，执行 `agent-cli-x firewall open`。</sub>

**3 · 配对**。先在项目主机上运行 `agent-cli-x fingerprint` 核对指纹，再到 AI 助手所在的机器上执行刚才打印的 `agent-cli-x peer add …`，然后试一下：

```bash
agent-cli-x info build-01
agent-cli-x exec build-01 --cwd proj: "git status"
```

**4 · 告诉 AI 助手**。安装 [Skill](skills/agent-cli-x/SKILL.md)，约 1k token，用到时才加载。以 Claude Code 为例：

```bash
mkdir -p ~/.claude/skills/agent-cli-x
agent-cli-x skill > ~/.claude/skills/agent-cli-x/SKILL.md
```

之后直接说：“在 build-01 上跑测试，把失败的修好。”其他助手可以运行 `agent-cli-x skill` 阅读同一份指南。

## 功能

### 执行命令

```bash
agent-cli-x exec build-01 --cwd proj:web --timeout 1200 "pnpm build"
agent-cli-x exec build-01 --script ./release.sh          # 发送本地脚本，没有引号问题
agent-cli-x exec build-01 --out fix.patch "git diff"     # stdout 完整写入本地文件
agent-cli-x exec build-01 --detach "cargo test"          # 后台任务，用 job logs / list / kill 管理
agent-cli-x exec build-01,win-01 "git pull"              # 多台机器同时执行，也可以用 @all
```

远端命令的退出码原样返回。`serve` 重启或升级时，后台任务继续运行（systemd 下需使用参考文档里的配置）。

### 操作文件

| | |
| :-- | :-- |
| **查找** | `find` 按文件名，`grep` 按内容并可带上下文；结果有上限，可以继续取 |
| **读取** | `read` 一次可读多个文件和行范围 |
| **修改** | `edit` 替换唯一匹配的文本，也可以批量修改，要么全部生效，要么都不改；`write` 写入文件 |
| **撤销** | `rollback <peer> <op_id>` 撤销写入、编辑、上传、同步推送或删除；`rm` 默认移到回收站 |
| **传输** | `put` 上传、`get` 下载，`cp` 在两台对端之间直接复制 |

### 双向同步项目

```bash
agent-cli-x sync build-01 . proj: --dry-run    # 先看计划
agent-cli-x sync build-01 . proj:              # 只传新增和改过的文件
agent-cli-x sync build-01 . proj: --pull       # 把对端的改动取回来
```

`sync` 遵守 `.gitignore`，并记住上一次同步的状态。只在接收一侧改过的文件保持不动；同一个文件两边都改过时，它会停下来，什么都不改。

### 借用另一台机器的网络

```bash
agent-cli-x forward build-01 5173 -- curl -s http://127.0.0.1:5173/   # 在本机访问它的开发服务
agent-cli-x proxy build-01 -- pnpm install                            # 在本机运行，经它下载
```

`forward` 只能访问对端回环地址上的端口。`proxy` 默认关闭，由对端的所有者开启。

### 适配 Windows

AI 助手习惯写 POSIX 命令。在 Windows 对端上，agent-cli-x 会自动找到 WinuxCmd、coreutils、busybox、Git for Windows 或 MSYS2，让 PowerShell 里也能用 `grep`、`sed`、`head` 等工具。`--shell bash` 用的是 Git Bash，不会误入 WSL。它还会预先启动空闲的 PowerShell，本地实测一条简单命令的往返从 520 毫秒降到约 170 毫秒。

对端所有者允许后，助手可以用 `desktop screenshot` 和 `desktop windows` 查看 Windows 桌面。这项功能只读，默认关闭。

### 把任务交给另一台机器上的助手

对端装有 Codex、Claude Code 或 Gemini CLI 时，你的助手可以把项目同步过去，在后台启动对方，再读取结论、审阅 diff。进入你这边上下文的只有任务说明、结论和 diff。做法见[完整示例](docs/reference.md#delegating-work-to-an-agent-on-a-peer)（英文）。

### 维护这些机器

`info @all` 查看各对端是否在线和版本，`doctor` 检查本机配置，`upgrade <peer> --latest` 远程升级对端。

### 机器换了 IP 也能找到

```bash
agent-cli-x hub serve     # 在一台地址固定的机器上运行
agent-cli-x hub invite    # 打印加入命令，拿到其他机器上执行
```

机器加入这个小型地址簿后，DHCP 换了地址也不会失联。已登记的对端在旧地址上连不通时，agent-cli-x 会向 hub 查询，在新地址上核对登记的证书指纹，更新 `peers.toml`，再执行你的命令。hub 是可选的，命令和文件都不经过它。配置方法见[使用参考](docs/reference.zh-CN.md#hub对端-ip-会变时)。

## 桌面版（Windows）

不想用命令行，可以从[发布页](https://github.com/Fracizz/agent-cli-x/releases/latest)下载 `agent-cli-x-desktop-*-x86_64-windows.exe` 直接运行：一个免安装的文件，内嵌 CLI。它可以配对机器、查看在线状态、跟踪后台任务、撤销其他机器对本机文件的改动，并修好开机自启和防火墙。界面支持中文和英文。构建方法见 [desktop/README.md](desktop/README.md)。

## 开机自启

`serve` 一旦停止，就没法从远端把它启动，所以建议每台开放的机器都配置自启。参考文档里有可直接使用的 [systemd 和 Windows 任务计划程序配置](docs/reference.md#start-at-boot-recommended)（英文），配好后运行 `agent-cli-x doctor` 检查。

## 安全与隐私

- **连接**使用 TLS 并固定证书指纹，指纹变了就拒绝调用。
- **访问**需要令牌。每个调用方可以有自己的令牌，随时能撤销；`token add guest --code` 签发 4 小时后过期的临时令牌。配对是单向的：A 能访问 B，不代表 B 能访问 A。
- **文件命令**只能访问登记过的工作区，并遵守按路径设置的读、建、改、删权限。`.env` 和私钥文件默认禁止访问。
- **`exec` 不受上面的文件规则限制**。需要强隔离时，请用单独的低权限用户运行 `serve`。
- **每次请求**都会写入被访问机器上的审计日志。
- **没有中转服务器，也没有遥测**：机器之间直接连接。agent-cli-x 默认只会自己发起每天一次的 GitHub 新版本检查，设置 `AGENT_CLI_X_NO_UPDATE_CHECK=1` 即可关闭。如果把机器加入了你自建的 hub，它还会向 hub 上报机器名、证书指纹和地址。

详见[安全与权限](docs/reference.zh-CN.md#安全与权限)。

## 文档

| | |
| :-- | :-- |
| **[使用参考](docs/reference.zh-CN.md)** | 授权、同步、转发、代理和输出上限的中文说明 |
| **[完整参考](docs/reference.md)**（英文） | 全部命令、配置字段和安全规则 |
| **[多台机器](docs/reference.md#multiple-machines)**（英文） | 令牌、远程升级、更换端口、对端 IP 变化（hub）、单向访问 |
| **[配置](docs/reference.md#configuration)**（英文） | `config.toml`、路径权限和性能 |
| **[退出码](docs/reference.md#exit-codes)**（英文） | 每个退出码的含义 |
| **[Agent Skill](skills/agent-cli-x/SKILL.md)** | 给 AI 助手看的简短指南 |

## 开发

```bash
cargo build --locked --release
cargo fmt --check && cargo clippy --all-targets && cargo test
```

使用同步 Rust 和 rustls 编写，没有异步运行时，也不依赖 OpenSSL。开发约定见 [AGENTS.md](AGENTS.md)。

## 许可证

[MIT](LICENSE)
