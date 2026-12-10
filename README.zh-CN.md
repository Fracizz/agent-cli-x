# agent-cli-x

[English](README.md) · **简体中文**

在当前终端调用另一台机器编译或跑测试，查看日志，也可以读写已登记项目中的文件。调用端和远端使用同一个二进制，命令输出与文件读取都有默认上限，方便 AI 编程助手直接处理。

[下载 Windows / Linux 版](https://github.com/Fracizz/agent-cli-x/releases/latest) · [快速开始](#快速开始) · [Agent Skill](skills/agent-cli-x/SKILL.md) · [安全与权限](#安全与权限)

## 安装

在调用端和目标主机上安装。发布页提供 Windows x64、Linux x64 与 Linux ARM64（aarch64）的预编译二进制。解压后把可执行文件加入 PATH，例如 Windows 的用户 `%USERPROFILE%\bin` 或 Linux 的 `~/.local/bin`。

源码安装需要 Rust 1.88 或更新版本。

```bash
cargo install --git https://github.com/Fracizz/agent-cli-x
```

在已克隆的仓库中，也可执行 `cargo build --locked --release`，再将 `target/release/` 里的程序加入 PATH。

## 快速开始

在项目所在主机上，用负责跑构建的用户执行。将工作区路径换成项目的真实路径，并确保调用端可在可信网络上访问监听端口。Windows 可使用 `--workspace proj=D:/code/proj`。

```bash
agent-cli-x init --name build-01 --workspace proj=/home/me/proj
agent-cli-x serve
agent-cli-x token add dev-workstation
```

不加 `--workspace` 时，主机的用户主目录会作为工作区 `home`（可读写）提供，授权后即可直接操作。要加目录，在主机上执行 `agent-cli-x workspace add proj /home/me/proj --default`，或由已授权的调用端执行 `agent-cli-x workspace add build-01 proj /home/me/proj --default`。它会保留注释地修改 `config.toml`，按 `serve` 的规则校验并重启 `serve`，不用手改配置；配置了任意工作区后，自动的 `home` 工作区不再提供。工作区名至少 2 个字符；工作区在 Windows 的 `C:` 盘上时加 `--allow rcud` 放开写权限。

在项目主机上运行 `agent-cli-x fingerprint`，核对配对命令里的指纹。在调用端执行 `token add` 打印的配对命令，填写可达地址并使用已核对的指纹。然后检查连接，在登记的工作区运行测试。

```bash
agent-cli-x info build-01
agent-cli-x exec build-01 --cwd proj: cargo test
```

临时授权可改用授权码：`agent-cli-x token add guest --code` 签发全权限临时令牌，默认 4 小时有效，`--ttl 8h` 延长到 8 小时；到期后调用返回 101，用 `token rotate guest` 续期；所有授权码都到期且tokens.toml 中没有长期令牌（默认令牌不计）时，`serve` 自动停止（退出码 0）。一次性使用时可跳过 `init`：本机未初始化时 `token add` 会先按默认值自动初始化；本机 `serve` 未运行时会提示先执行 `agent-cli-x serve`。

如果配对时用了其他名字，把 `build-01` 换成登记的名字。需要再次查看默认令牌的配对命令时，在项目主机运行 `agent-cli-x whoami --pair`。

`serve` 默认在后台运行，监听就绪后返回 PID，关掉终端仍可继续运行。启动时会检查一次入站防火墙：缺规则时，以管理员 / root 运行会自动放行（Windows 按程序放行，长期有效，改端口、升级都无需再改），否则在终端提示一次，按提示执行 `agent-cli-x firewall open` 即可。日志在 `~/.agent-cli-x/serve-logs/`。排查问题或交给服务管理器时用 `serve --foreground`。在本机执行 `agent-cli-x stop` 可停止服务（只能在本机执行，后台任务继续运行；配置了开机自启时下次开机仍会启动）。配置重启后自动启动，可参考 [Linux systemd 与 Windows 任务计划程序示例](README.md#start-at-boot-recommended)，再运行 `agent-cli-x doctor` 验证。

给 Codex、Claude Code 等助手使用时，可安装 [Agent Skill](skills/agent-cli-x/SKILL.md)，或运行 `agent-cli-x skill` 查看。

## 常用操作

| 操作 | 命令 |
| --- | --- |
| 查在线状态、系统、Shell 和工作区 | `agent-cli-x info build-01` |
| 在登记的项目目录跑命令 | `agent-cli-x exec build-01 --cwd proj: cargo test` |
| 读取文件的指定行 | `agent-cli-x read build-01 proj:Cargo.toml --lines 1:40` |
| 按文件名查找 | `agent-cli-x find build-01 '*.rs' proj:` |
| 将远端文件下载到本机 | `agent-cli-x get build-01 proj:Cargo.toml ./remote-Cargo.toml` |
| 把本地目录增量同步到远端（只传有变化的文件） | `agent-cli-x sync build-01 ./web proj:web --delete` |
| 把远端的改动取回本地 | `agent-cli-x sync build-01 ./web proj:web --pull` |
| 在本机访问远端的开发服务 / 调试 / 数据库端口 | `agent-cli-x forward build-01 5173 -- curl -s http://127.0.0.1:5173/` |
| 把本地文件作为远端命令的标准输入 | `agent-cli-x exec build-01 --stdin dump.sql "psql app"` |
| 诊断本机服务与已登记的对端 | `agent-cli-x doctor` |

路径用 `工作区名:相对路径`。使用 `exec --detach` 可运行后台任务，再通过 `job list`、`job logs` 或 `job kill` 管理。可用 `rollback` 撤销支持回滚的写入、编辑、上传与删除操作。完整语法见[命令参考](README.md#commands)。

## 远程开发

- **`sync`**：先发清单（路径、大小、sha256），只传新增或变化的文件；默认推送到对端，`--pull` 把对端的改动取回本地。遵守 `.gitignore`（`--no-ignore` 关闭）与 `--exclude`，跳过 `.git` 和符号链接。每次同步都会记录在 `~/.agent-cli-x/sync/`，下次按三方比对：只在接收一侧改过的文件保持不动并提示，两侧都改过的是冲突（退出码 105，什么都不改）；`--force` 不看记录，让接收一侧与发送一侧一致。`--delete` 删除发送一侧已没有的文件，但任一侧 `.gitignore` 忽略的、接收一侧上次同步后新建的不删。推送是同一次操作，`rollback <op_id>` 全部撤销；取回时被覆盖或删除的本地文件备份在 `~/.agent-cli-x/sync-backup/`（保留 7 天）。`--dry-run` 只看计划。
- **`exec --out <文件>`**：stdout 完整写入本地文件（不截头尾），屏幕上只有一行汇总，适合取 `git diff` 补丁或生成的文本。
- **委派给对端的 AI**：对端装有 codex / claude / gemini 时（`info` 会列出），可以 `sync` 过去，`exec --detach --script` 运行它，读它写在文件里的结论，`exec --out` 取 diff 审阅，再 `sync --pull` 取回。本机上下文只有任务说明、结论和 diff，对方的 token 记在它自己的账号上。详见 [Delegating work to an agent on a peer](README.md#delegating-work-to-an-agent-on-a-peer)。
- **`forward`**：本机 `127.0.0.1` 上的端口映射到对端回环地址上的端口，`PORT` 两端同号，`LOCAL:REMOTE` 换本机端口。带 `-- 命令` 时只在命令运行期间转发并透传退出码，否则一直转发到 Ctrl+C。对端默认允许（`exec` 本来也能访问这些端口），可用 `[policy] port_forward = false` 关闭；只能连对端回环地址。
- **`exec --stdin`**：本地文件（`-` 为管道）作为远端命令的标准输入，最多 8 MB，不能与 `--detach` 同用。PowerShell 里用 `[Console]::In.ReadToEnd()` 读取。
- **Windows 对端的 POSIX 命令**：`serve` 依次探测 WinuxCmd、uutils coreutils、busybox、Git for Windows（`usr\bin`）、MSYS2，默认（`posix_tools = "path"`）把目录追加到 `exec` 的 PATH 末尾，`grep`、`sed`、`head`、`tail`、`wc`、`xargs` 等可直接用，`ls`、`cat`、`rm`、`cp`、`mv`、`sort` 仍是 PowerShell 命令，`peer list` / `info` 显示 `pwsh+tools`。设为 `"full"` 后这些名字也指向 POSIX 程序（显示 `pwsh+posix`），cmdlet 仍可用全名调用。只有 `coreutils.exe` / `busybox.exe` 这类多调用程序时，会在 `~/.agent-cli-x/posix/` 为每个子命令建一次硬链接；`posix_dir` 可指定目录或程序。装好工具后重启 `serve`。
- **bash**：Windows 上 `--shell bash` / `sh` 使用 Git Bash（或 MSYS2），不会用 `System32\bash.exe`（那是 WSL 启动器）。
- **登录环境**（`login_env = true`，默认）：Linux 上 `serve` 启动后在后台运行一次登录 shell，把 `~/.profile`、`~/.bashrc` 里的 PATH（nvm、rustup、Go 等）交给 `exec`，systemd 启动的服务也能找到这些工具；Windows 上每次 `exec` 补上 `serve` 启动后才写进注册表的 PATH，之前 `exec` 里新装的工具无需重启即可使用。
- `info` 列出对端已安装的常用开发工具（git、rg、python、node、cargo、go、docker 等）。

详见 [Port forwarding](README.md#port-forwarding) 与 [Remote development on Windows](README.md#remote-development-on-windows)。

## 经对端下载（代理）

本机下载慢、某台对端网络好时，命令仍在本机执行，流量经对端出去：

```bash
agent-cli-x proxy build-01 -- pnpm install
agent-cli-x proxy build-01 -- git clone https://github.com/owner/repo
```

默认关闭：在对端 `config.toml` 的 `[policy]` 下设 `net_proxy = true`，执行 `agent-cli-x serve --check` 后重启服务，`info` 显示 `network proxy: enabled` 即可使用。仅对识别 `HTTP_PROXY` / `HTTPS_PROXY` 的程序有效（npm、pnpm、pip、uv、cargo、git over HTTPS、curl 等，SSH 与 Java 工具不识别）；结束时 stderr 汇总连接数与流量，显示 `no connections` 表示命令没有走代理。对端默认拒绝访问其回环、链路本地和本机地址，但能访问它可达的局域网地址；`--no-relay` 令牌不能使用。详见[代理参考](README.md#network-proxy)。

## 输出上限

普通输出和 JSON 使用同样的数据预算。输出被截断时，命令会给出日志路径或继续读取的参数。

| 操作 | 默认上限与续读方法 |
| --- | --- |
| `exec` / `job logs` | 头尾各 100 行、各 16 KB，单行 2000 字符。截断时保留完整本机日志 |
| 多主机 `exec` | 每台主机头尾各 50 行、各 8 KB，分别保存完整日志 |
| `read` 未指定结束行 | 2000 行 / 64 KB，单行 2000 字符，多文件共用同一窗口。用 `--lines N:` 或 `path#N:` 继续 |
| `ls` | 500 条 / 60 KB 条目 JSON。用 `--offset` 分页，用 `--max` 调整条数 |
| `find` | 按修改时间倒序，默认 200 条。缩小范围或调整 `--max` |
| `grep` | 200 条匹配或文件 / 60 KB 条目 JSON（含上下文），单行 300 字符。可分页或用 `--glob` 缩小范围 |
| `sync` | 总数之后最多列出 30 条变更路径（`+` 写入，`-` 删除）和 30 条冲突；保持不动、跳过的文件各列 10 个并给总数。同步前用 `--dry-run --json` 查看同一份计划 |

Windows 桌面查看功能默认关闭。目标主机启用后，可只读列出窗口或捕获屏幕可见区域，常规截图预览最长边为 1600 像素、PNG 最多 1 MB。会话、权限和其他输出上限见[桌面查看](README.md#native-windows-desktop-observation)与[输出参考](README.md#output-limits)。

## 多台机器

可在多台机器上分别运行 `serve` 并登记所需的对端。连接关系按方向配置，由被访问的一方为调用者签发令牌。可为每个调用者单独撤销或轮换令牌。用 `exec A,B,C` 或 `exec @all` 并行运行命令，用 `info @all` 查看各端的在线状态和版本。

后台任务由独立进程管理，通常可跨服务重启继续运行。systemd 需按自启示例配置 `KillMode=process`。对端升级、重启、迁移端口和单向权限见[多主机参考](README.md#multiple-machines)。

## 安全与权限

- 适用于你管理的机器和可信网络。连接使用 TLS 并固定服务端指纹，调用需要令牌。
- 文件接口经过工作区、拒绝列表以及按路径配置的读写权限检查。工作区与访问规则保存在 `~/.agent-cli-x/config.toml`。可用 `AGENT_CLI_X_HOME` 指定配置目录。
- `exec` 以运行 `serve` 的系统用户权限执行。工作区规则只检查文件接口和工作目录，Shell 命令的隔离由系统权限负责。需要强隔离时，使用独立的低权限系统用户，并配置文件系统权限。
- 写入、编辑和上传会保留备份，文件删除默认使用系统回收站。请求写入 `~/.agent-cli-x/audit/`，记录来源 IP 和调用令牌名称。

[配置字段](README.md#configuration) · [安全模型](README.md#security-model) · [退出码](README.md#exit-codes)

## 许可证

[MIT](LICENSE)
