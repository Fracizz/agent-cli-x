# agent-cli-x 使用参考

[English（完整版）](reference.md) · **简体中文** · [返回 README](../README.zh-CN.md)

这里是常用功能的中文说明。全部命令、配置字段和退出码以[英文完整参考](reference.md)为准。

[配置与授权](#配置与授权) · [常用操作](#常用操作) · [远程开发](#远程开发) · [经对端下载（代理）](#经对端下载代理) · [输出上限](#输出上限) · [多台机器](#多台机器) · [自部署 Hub](#自部署-hub) · [安全与权限](#安全与权限)

## 配置与授权

不加 `--workspace` 时，主机的用户主目录会作为工作区 `home`（可读写）提供，授权后即可直接操作。要加目录，在主机上执行 `agent-cli-x workspace add proj /home/me/proj --default`，或由已授权的调用端执行 `agent-cli-x workspace add build-01 proj /home/me/proj --default`。它会保留注释地修改 `config.toml`，按 `serve` 的规则校验并重启 `serve`，不用手改配置；配置了任意工作区后，自动的 `home` 工作区不再提供。工作区名至少 2 个字符；工作区在 Windows 的 `C:` 盘上时加 `--allow rcud` 放开写权限。

临时授权可改用授权码：`agent-cli-x token add guest --code` 默认签发全权限临时令牌，可加 `--restricted` 启用[受限模式](#受限项目令牌)，默认 4 小时有效，`--ttl` 支持 1 秒至 90 天；到期后调用返回 101，用 `token rotate guest` 续期；所有授权码都到期且tokens.toml 中没有长期令牌（默认令牌不计）时，`serve` 自动停止（退出码 0）。一次性使用时可跳过 `init`：本机未初始化时 `token add` 会先按默认值自动初始化；本机 `serve` 未运行时会提示先执行 `agent-cli-x serve`。

如果配对时用了其他名字，把 `build-01` 换成登记的名字。需要再次查看默认令牌的配对命令时，在项目主机运行 `agent-cli-x whoami --pair`。

监听全部网卡时，配对命令优先使用局域网 IPv4，Hyper-V 外部交换机也可作为首选。自动选择时排除可识别的代理网卡，保留低优先级的 VPN 和 /32 地址。邀请末尾的 `--fallback 10.0.0.2,10.0.0.3` 最多指定三个备用 IPv4，沿用首选地址的端口。请仅向受信任的调用方分享这份包含候选地址的邀请。指定监听 IP 时只生成单地址命令。

如果邀请显示 `peer-ip.invalid`，请把它换成调用端能访问的对端 IP，保留端口。如果双方已加入同一 Hub 且对端已开启中继，也可以把整个地址（含端口）换成 `hub://` 并移除 `--fallback` 及其值。

`peer add` 连接前会去重，跳过与调用端本机网卡地址相同的非回环 IPv4。所有地址都指向本机时返回 110，不登记机器。显式指定的回环地址仍可用于端口转发。调用端按顺序尝试连接，每个地址的 TCP 连接和 TLS 读取超时各为 3 秒。多地址配对必须提供指纹，所有候选都使用同一指纹，握手通过后才发送令牌。仅在发送请求前遇到连接错误才会切换，指纹不符、授权失败或已发送请求时立即停止。成功后仅登记实际连通的地址。旧版 CLI 请删除末尾的 `--fallback` 及其值，按需替换主地址。桌面版可直接点选单个地址复制。

`peer add` 核对指纹后会向对端提供本机电脑名。对端在配对鉴权成功时记录来源 IP 和电脑名，用于显示访问者。电脑名不参与身份校验。常规 `info` 检查不会重复上报。

`serve` 默认在后台运行，监听就绪后返回 PID，关掉终端仍可继续运行。启动时会检查一次入站防火墙：缺规则时，以管理员 / root 运行会自动放行（Windows 按程序放行，长期有效，改端口、升级都无需再改），否则在终端提示一次，按提示执行 `agent-cli-x firewall open` 即可。日志在 `~/.agent-cli-x/serve-logs/`。排查问题或交给服务管理器时用 `serve --foreground`。在本机执行 `agent-cli-x stop` 可停止服务（只能在本机执行，后台任务继续运行；配置了开机自启时下次开机仍会启动）。配置重启后自动启动，可参考 [Linux systemd 与 Windows 任务计划程序示例](reference.md#start-at-boot-recommended)，再运行 `agent-cli-x doctor` 验证。

源码安装需要 Rust 1.88 或更新版本。下载依赖时，优先通过 Cargo 的源替换配置使用适合构建机器的可信 crates.io 镜像，没有合适镜像时使用 crates.io。然后在仓库中执行 `cargo build --locked --release`，再将 `target/release/` 里的程序加入 PATH。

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

用 `agent-cli-x -h` 快速查找命令，`agent-cli-x --help` 了解不同任务该用哪个命令，`agent-cli-x help exec` 查看具体参数。`job list B --max 10` 仍兼容 `--limit`。`ls` 和 `grep` 的 `--offset` 使用上一页的 `next_offset` 跳过条目，`job logs` 则使用上一轮返回的字节位置 `offset`。

路径用 `工作区名:相对路径`。使用 `exec --detach` 可运行后台任务，再通过 `job list`、`job logs` 或 `job kill` 管理。可用 `rollback` 撤销支持回滚的写入、编辑、上传与删除操作。完整语法见[命令参考](reference.md#commands)。

## 远程开发

- **`sync`**：先发清单（路径、大小、sha256），只传新增或变化的文件；默认推送到对端，`--pull` 把对端的改动取回本地。遵守 `.gitignore`（`--no-ignore` 关闭）与 `--exclude`，跳过 `.git` 和符号链接。每次同步都会记录在 `~/.agent-cli-x/sync/`，下次按三方比对：只在接收一侧改过的文件保持不动并提示，两侧都改过的是冲突（退出码 105，什么都不改）；`--force` 不看记录，让接收一侧与发送一侧一致。`--delete` 删除发送一侧已没有的文件，但任一侧 `.gitignore` 忽略的、接收一侧上次同步后新建的不删。推送是同一次操作，`rollback <op_id>` 全部撤销；取回时被覆盖或删除的本地文件备份在 `~/.agent-cli-x/sync-backup/`（保留 7 天）。`--dry-run` 只看计划。
- **`exec --out <文件>`**：stdout 完整写入本地文件（不截头尾），屏幕上只有一行汇总，适合取 `git diff` 补丁或生成的文本。
- **委派给对端的 AI**：对端装有 codex / claude / gemini 时（`info` 会列出），可以 `sync` 过去，`exec --detach --script` 运行它，读它写在文件里的结论，`exec --out` 取 diff 审阅，再 `sync --pull` 取回。本机上下文只有任务说明、结论和 diff，对方的 token 记在它自己的账号上。详见 [Delegating work to an agent on a peer](reference.md#delegating-work-to-an-agent-on-a-peer)。
- **`forward`**：本机 `127.0.0.1` 上的端口映射到对端回环地址上的端口，`PORT` 两端同号，`LOCAL:REMOTE` 换本机端口。带 `-- 命令` 时只在命令运行期间转发并透传退出码，否则一直转发到 Ctrl+C。对端默认允许（`exec` 本来也能访问这些端口），可用 `[policy] port_forward = false` 关闭；只能连对端回环地址。
- **`exec --stdin`**：本地文件（`-` 为管道）作为远端命令的标准输入，最多 8 MB，不能与 `--detach` 同用。PowerShell 里用 `[Console]::In.ReadToEnd()` 读取。
- **Windows 对端的 POSIX 命令**：`serve` 依次探测 WinuxCmd、uutils coreutils、busybox、Git for Windows（`usr\bin`）、MSYS2，默认（`posix_tools = "path"`）把目录追加到 `exec` 的 PATH 末尾，`grep`、`sed`、`head`、`tail`、`wc`、`xargs` 等可直接用，`ls`、`cat`、`rm`、`cp`、`mv`、`sort` 仍是 PowerShell 命令，`peer list` / `info` 显示 `pwsh+tools`。设为 `"full"` 后这些名字也指向 POSIX 程序（显示 `pwsh+posix`），cmdlet 仍可用全名调用。只有 `coreutils.exe` / `busybox.exe` 这类多调用程序时，会在 `~/.agent-cli-x/posix/` 为每个子命令建一次硬链接；`posix_dir` 可指定目录或程序。装好工具后重启 `serve`。
- **bash**：Windows 上 `--shell bash` / `sh` 使用 Git Bash（或 MSYS2），不会用 `System32\bash.exe`（那是 WSL 启动器）。
- **登录环境**（`login_env = true`，默认）：Linux 上 `serve` 启动后在后台运行一次登录 shell，把 `~/.profile`、`~/.bashrc` 里的 PATH（nvm、rustup、Go 等）交给 `exec`，systemd 启动的服务也能找到这些工具；Windows 上每次 `exec` 补上 `serve` 启动后才写进注册表的 PATH，之前 `exec` 里新装的工具无需重启即可使用。
- `info` 列出对端已安装的常用开发工具（git、rg、python、node、cargo、go、docker 等）。

详见 [Port forwarding](reference.md#port-forwarding) 与 [Remote development on Windows](reference.md#remote-development-on-windows)。

## 经对端下载（代理）

安装和下载时，优先从实际下载的机器直连可信的当地镜像或包源，没有合适镜像时使用上游源。如果直连仍慢，可以在本机执行命令，让流量走网络更快的对端。

```bash
agent-cli-x proxy build-01 -- pnpm install
agent-cli-x proxy build-01 -- git clone https://github.com/owner/repo
```

默认关闭：在对端 `config.toml` 的 `[policy]` 下设 `net_proxy = true`，执行 `agent-cli-x serve --check` 后重启服务，`info` 显示 `network proxy: enabled` 即可使用。仅对识别 `HTTP_PROXY` / `HTTPS_PROXY` 的程序有效（npm、pnpm、pip、uv、cargo、git over HTTPS、curl 等，SSH 与 Java 工具不识别）；结束时 stderr 汇总连接数与流量，显示 `no connections` 表示命令没有走代理。对端默认拒绝访问其回环、链路本地和本机地址，但能访问它可达的局域网地址；`--no-relay` 令牌不能使用。详见[代理参考](reference.md#network-proxy)。

### 单文件下载

```bash
agent-cli-x fetch build-01 https://example.com/big.zip --out ./big.zip
agent-cli-x fetch build-01 "$URL" --out ./tool.zip --sha256 "$SHA256" --json
```

- `--via auto` 先走代理隧道，在收到有效 HTTP 响应前连接失败时切换到对端下载。`--via proxy` 由本机完成 HTTPS 握手，适合带私密参数的链接。`--via peer` 会把含查询参数的完整 URL 发给对端，对端下载后将数据和 SHA-256 传回，自动清理临时文件。此模式要求对端支持 `fetch`，受 `max_transfer_mb` 限制。两种路径都需要开启 `net_proxy`，每次跳转都遵守 `net_proxy_local` 和 `--no-relay`，无需额外安装下载工具。
- 默认比对接收内容与落盘文件的 SHA-256。提供发布方的 64 位十六进制 `--sha256` 可额外核对来源。校验通过后才通过同目录硬链接生成目标文件，不支持硬链接的磁盘（exFAT、FAT32、部分网络共享）改为移动。生成失败时，错误信息会给出已校验文件的路径。目标已存在或摘要不符返回 105。
- 临时故障默认重试两次，`--retries` 可设 0 到 8。源站提供强 ETag 或指定了预期哈希时，中断的文件保留在目标旁的 `.acx-fetch-*` 隐藏目录，重跑同一命令可续传。源站忽略范围请求时从头下载，返回错误范围时允许一次完整重试。每次传输正文最长 30 分钟，连续 30 秒收不到数据时超时。下载较慢时每 30 秒在 stderr 输出一行进度；经对端下载时，在对端下完之前显示 `waiting for data`。
- 成功只输出一行。JSON 包含实际路径 `via`、尝试次数 `attempts`、已复用字节数 `resumed_bytes`、总字节数 `bytes`、`sha256` 和目标文件 `out`。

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

- 构建和测试日志可用 `agent-cli-x exec B --smart "cargo test"` 或 `agent-cli-x job logs B ID --smart --follow`。调用结束时按原有行数和字节总预算输出，同一输出流上连续完全相同的完整行会折叠。`[L12 ×8]` 表示从本次读取的第 12 行起共出现 8 次。即使退出码为 0，也优先展示错误、上下文、堆栈和警告。长行可保留开头、诊断片段和结尾。规则可能漏判，查询结果和补丁请保留普通模式。`--smart` 与 `--full`、`--out`、`--detach` 互斥。
- 折叠掉的副本计入省略总数。JSON 的 `log` 字段给出本次接收的完整解码日志路径，正文省略标记不再重复该路径。保存失败时 `log` 为空并返回 `log_error`。对端任务日志写入不完整时返回 `remote_log_error`。检查磁盘后可以重新读日志。避免重复执行有副作用的命令。
- `agent-cli-x job logs B ID --json` 返回 `status`、`exit_code`、下一次读取的 UTF-8 字节位置 `offset`。将返回值原样传给 `agent-cli-x job logs B ID --offset N --follow`，只取新增内容。游标包含已省略的文本，补看时沿用原来的起点。新版对端在偏移越界或切开 UTF-8 字符时返回 110。
- 任务成功需同时满足 `status=exited` 和 `exit_code=0`。运行中和丢失时 JSON 的 `exit_code` 均为空，CLI 分别返回 0 和 1。被终止返回 137。超时返回 104，状态为 `timed_out`。已收到完整数据帧后连接中断会给出 `status=unknown`、续读位置和错误原因。

Windows 桌面查看功能默认关闭。目标主机启用后，可只读列出窗口或捕获屏幕可见区域，常规截图预览最长边为 1600 像素、PNG 最多 1 MB。会话、权限和其他输出上限见[桌面查看](reference.md#native-windows-desktop-observation)与[输出参考](reference.md#output-limits)。

## 多台机器

可在多台机器上分别运行 `serve` 并登记所需的对端。连接关系按方向配置，由被访问的一方为调用者签发令牌。可为每个调用者单独撤销或轮换令牌。用 `exec A,B,C` 或 `exec @all` 并行运行命令，用 `info @all` 查看各端的在线状态和版本。

后台任务由独立进程管理，通常可跨服务重启继续运行。systemd 需按自启示例配置 `KillMode=process`。对端升级、重启、迁移端口和单向权限见[多主机参考](reference.md#multiple-machines)。

### 自部署 Hub

在两台机器都能访问的服务器上运行独立的 `hub serve`。地址上报、查询和中继共用一个 TCP 端口，默认 47822。服务器无需运行普通的 `serve`，也不需要保存对端令牌。

```bash
# 在 Hub 服务器的两个终端中分别运行。替换为外部可访问的域名或 IP。
agent-cli-x hub serve
agent-cli-x hub invite --host hub.example.org
```

也可以从仓库源码使用 [Docker Compose](../deploy/hub/compose.yaml) 部署。

```bash
cd deploy/hub
docker compose up -d --build
docker compose exec hub agent-cli-x hub invite --host hub.example.org
```

容器的证书、接入密钥和地址记录保存在命名卷 `hub-data`。保留该卷以便升级。自定义外部端口时，例如在启动前设置 `export HUB_PORT=16003`，生成邀请时也加上 `--port 16003`。反向代理需透传原始 TCP。systemd 单元和密钥更换见[英文参考](reference.md#self-hosted-hub)。

#### Cloudflare Pages Hub

[Cloudflare 部署配置](../deploy/hub/cloudflare)使用免费 Workers 和 SQLite Durable Object，Pages 提供客户端使用的 `pages.dev` 域名。客户端验证该域名的 HTTPS 证书，配对端之间仍经中继验证已登记的证书指纹。

先让 Wrangler 使用目标账号登录，再在仓库根目录运行。保留密钥文件供后续部署使用，只把密钥交给需要加入的机器。

```bash
umask 077
mkdir -p "$HOME/.config/agent-cli-x-cloudflare"
key="$HOME/.config/agent-cli-x-cloudflare/hub-join-key"
test -s "$key" || openssl rand -hex 24 > "$key"
(cd deploy/hub/cloudflare && npx wrangler deploy && npx wrangler secret put HUB_JOIN_KEY < "$key")
(cd deploy/hub/cloudflare/pages && npx wrangler pages project create agent-cli-x-hub --production-branch main --force)
(cd deploy/hub/cloudflare/pages && npx wrangler pages deploy public --branch main)
```

Pages 项目只创建一次。各机器使用部署输出的域名加入，需要接受入站中继的机器加 `--relay`。

```bash
agent-cli-x hub join wss://hub-example.pages.dev --key - < /path/to/hub-join-key
```

**让 A 访问 B**

1. 在 A、B 分别执行邀请中打印的 `agent-cli-x hub join …`。这条命令包含共享密钥，只发给可信机器。A 只发起访问时无需 `init`。
2. 确保 B 运行支持中继的 `agent-cli-x serve`，执行 `agent-cli-x hub relay on`，或在加入时加 `--relay`。几秒后用 `agent-cli-x hub status` 确认出现 `inbound relay online`。Windows 桌面版在 Hub 页开启中继。
3. 已配对的 A 直接执行 `agent-cli-x info B`，经中继时显示 `via hub`，JSON 中为 `via_hub: true`。首次配对且无法直连时，在 B 执行 `agent-cli-x token add A`，将生成的配对命令中的地址替换为 `hub://`，移除可能存在的 `--fallback` 及其值，保留 B 的指纹和令牌，在 A 执行。桌面版可在添加机器时勾选“仅通过 Hub 连接”。

```bash
# 在 A 执行。--token - 从标准输入读取 B 发给 A 的令牌。
agent-cli-x peer add B hub:// --fingerprint <B的指纹> --token -
agent-cli-x exec B "echo ok"
# 已登记的机器也可切换路径
agent-cli-x peer set B --addr hub://
agent-cli-x peer set B --addr 10.0.0.3:47821
```

- **路径选择**。普通地址先直连，失败后按已登记的指纹查询新地址。只有新地址的证书匹配才更新 `peers.toml`。对端中继在线时，短暂尝试新地址后仍连不上就走中继，保留原地址。只在业务请求发送前切换连接。`hub://` 始终走中继。`set-port` 需要直连验证新端口。
- **上报**。默认只启用地址发现。`serve` 在启动、地址或端口变化后约 10 秒内及每 10 分钟上报一次，额外上报的地址会跳过 VPN、代理和容器网卡。`hub join … --advertise <主机[:端口]>` 可指定地址。仅监听回环时默认不上报地址，显式开启中继仍允许远程访问。
- **授权**。接入密钥允许查询、申请中继。B 用本机证书建立反向连接。A 在中继上再次验证 B 的证书后才发送令牌。Hub 可见机器名、指纹、地址及流量大小和时间，无法读取业务明文。命令、文件、端口转发等仍执行 B 的令牌和策略检查。审计中的 `hub:IP` 是中继来源，不能代表 A 的真实 IP。
- **停用与恢复**。`hub relay off` 停止新入站中继，`hub leave` 退出 Hub。已有会话可以继续。Hub 停机时中继断开，直连仍可用，重启后 B 自动重连。状态中的 `relay_enabled` 是本机开关，`relay_online` 是控制连接状态，`registered` 表示有地址记录。
- **兼容与容量**。地址发现支持 0.0.26 及以上版本。中继要求 Hub、调用方和被访问端均使用支持中继的版本。旧配置默认关闭入站中继。每个 Hub 最多 32 条中继控制连接，共享 64 个连接处理名额。双向均空闲约 30 分钟后回收中继连接。

## 开机自启与桌面版（Windows）

- `agent-cli-x autostart enable --firewall`：为当前用户注册开机自启任务，并允许程序通过防火墙，只弹一次 UAC；`autostart status` 查看，`autostart disable` 删除。没有交互终端时只打印命令，确认屏幕前有人可加 `--uac`。
- 在 Windows 上运行 hub：`agent-cli-x autostart enable --hub --firewall`，立即启动并随开机运行；`autostart disable --hub` 停止并删除。
- 桌面版是内嵌 CLI 的单个 exe，放在哪里都能直接运行。本机没有 CLI 时，它会放一份到 `~/.local/bin` 并加入用户 PATH；已有 CLI 时不会自动替换，由界面提示更新。使用 MyGo 原生绘制，无需 WebView2。
- 桌面版的操作全部通过 CLI 完成，两者共用 `~/.agent-cli-x`。它自己的偏好保存在其中的 `desktop.json`。
- 不再使用时：在设置里关闭“登录后自动打开”，从托盘退出，删除 exe 即可。CLI、自启任务和配置会保留，可用 `agent-cli-x autostart disable`、`agent-cli-x stop` 停掉服务。

## 临时权限

新签发的具名令牌最长有效 90 天。普通签发默认 90 天，`--code` 默认 4 小时。存量长期配对和默认管理员凭据保持原期限。管理员在服务端使用 `policy status NAME` 查看权限，用 `policy lock NAME network --reason 工单号` 锁定沙箱网络，再按需使用 `policy grant NAME network --ttl 30m --reason 工单号` 临时放行。提前收回用 `policy revoke NAME network --reason 工单号`，恢复先前的策略。操作记录可用 `policy history NAME` 查看。

没有 Linux 沙箱时，Shell 仍能以服务账号写文件，因此只有同时锁定 `exec` 才能锁定 `write`。请先锁定 `exec`。恢复时先授予 `write`，有效期要长于 `exec`。

运行中的命令、后台任务和传输会持续复核授权。启动时具备的权限被收回或到期、令牌被轮换或删除，以及工作区、沙箱或项目环境文件读取权限变更时，它们会停止。增加权限和续期不会中断运行。`tokens.toml` 无法解析时，沿用最后一次有效的权限，直至到期。

可按命令执行、工作区写入、上传、下载、沙箱网络分别控制。普通执行模式的文件接口限制无法约束子进程。管理员需要在 Linux 服务端启用 `require_sandbox = true`，把受限身份迁移到独立沙箱，并把管理凭据存放在工作区之外。受限身份可以按审批调用固定任务。配置方式和限制见[权限与固定任务](reference.md#temporary-permissions)。

## 受限项目令牌

适用于可信 AI 的防误操作场景。在被控机上使用已更新的 CLI 和服务端，按需签发或修改具名令牌。

```bash
agent-cli-x token add build --restricted --workspace proj
agent-cli-x token add guest --restricted --code --ttl 4h
agent-cli-x token set build --restricted --workspace proj
agent-cli-x token set build --unrestricted
```

现场管理员可以按工作区指定受限预设。仅 `token add/set --restricted` 使用工作区默认值。直接 `token add NAME` 仍签发完整权限令牌。受限调用者不能自行切换预设。

| 预设 | 适用场景 | 项目 `.env` 直接读取 |
| --- | --- | --- |
| `strict` | 未指定现场默认值时的受限预设，命令以服务账号运行 | 拒绝 |
| `developer` | 可信 AI 开发，要求显式项目工作区 | Unix 默认允许，可关闭，仍受路径策略限制 |
| `sandbox` | Linux 独立 UID 和命名空间，需要配置工作区沙箱 | 拒绝，沙箱不可用时不降级 |

`--preset strict|developer|sandbox` 直接选择内置预设，忽略工作区默认模板。`--profile NAME` 使用现场模板中的工作区和权限。Windows 邀请窗口可选择“默认”“严格”“开发”或“自定义”。Windows 的开发预设也禁止直接读取 `.env`。建议指定项目工作区。省略时绑定当前默认工作区，未设置工作区时会使用自动开放的用户主目录 `home`。有多个工作区且无默认值时必须指定名称。默认令牌不支持受限模式。

受限令牌默认带有 `--no-relay`，禁止借道本机访问其他机器。签发时加 `--allow-relay` 可放开，调用者便能以完整权限使用本机保存的其他机器的令牌。将非受限令牌改为受限时也会默认禁止借道。已经是受限模式的令牌保留原设置，可用 `token set NAME --no-relay` 修改。`--unrestricted` 不改变借道设置。此项用于防止误操作，不是安全边界。

- 分享前核对签发端显示的工作区路径和批量传输权限。受限邀请使用随机别名，仍包含连接所需的地址和证书指纹。只分享配对命令，不要分享完整的签发 JSON。
- `peer list` 缓存 `restricted(工作区)`。权限变更后用 `info B` 刷新。切换到受限模式后，刷新会清除旧节点名、ID 和 POSIX 工具模式，保留自定义别名和备注。
- 可以使用 `git grep 'new Date('` 等命令搜索代码。常见的本机时间查询如 JavaScript 的 `Date()` 和 Python 的 `time.asctime()` 会被拒绝。下游命令和远程 PowerShell 脚本块单独判定，本机展开的表达式和后续本机命令仍会检查。
- 需要恢复文件时，将操作 ID 交给机主。受限写操作有备份时，JSON 返回 `can_rollback: false`。
- `info` 显示受限状态、系统平台、Shell、工作区名称和传输权限，隐藏主机身份、启动时间、执行账号、真实目录和工具清单。
- 文件接口和命令初始目录限于一个工作区，保留原有路径规则，额外排除 `.ssh`、`.env.prod`、`localtime`、`timezone` 等敏感路径。默认允许上传和推送同步，拒绝下载、从本机复制到其他机器和拉取同步。读写文件与批量传输的权限分开处理。
- 前台命令、`--script`、常见解释器的 `--stdin` 和后台任务都会检查常见的时间、时区、身份、环境、网络和代理查询。`date`、`Get-TimeZone`、`cat /etc/localtime` 会被拒绝。`ssh target date` 查询下游机器，允许执行。同一行另起的本机命令仍会检查。策略拒绝时返回 102，应停止该操作。
- 受限命令会检查直接访问本机主目录和凭据的操作，包括 `ls /root`、`cd ~`、`cat .sshctl/servers.json`、备份主机清单、导出凭据和本机重定向。文件接口也会保护相同的凭据路径及常见的本地环境配置。项目中可保留 `.env.example` 等模板。请通过已安装的 Git 和 sshctl 使用已有鉴权。可执行 `sshctl --secure exec target -- 'echo ok'`，直接读取包装脚本或复制清单会被拒绝。请将私人文件放在共享工作区之外。
- 在服务端路径策略允许时，启用了 `read_project_env` 的 Unix 开发令牌可用 `read peer proj:web/.env` 读取项目中名为 `.env` 的单个文件。Linux 的 sh 和 Bash 还支持前台独立执行 `cat web/.env`，不能附带重定向、管道、标准输入或环境覆盖。服务端检查文件后将已打开的文件描述符交给系统 cat。此项读取权限不适用于自动主目录工作区、服务用户主目录、隐藏目录、链接、沙箱令牌、后台命令、传输或写入。`.env.local` 和 `.env.prod` 等文件仍受保护。调用者可以看到其中的敏感值。默认 `deny_paths` 中的 `**/.env` 仍会阻止读取，启用前请核对工作区范围和服务端规则。
- 在 sh 和 Bash 中，将项目内的固定排除项放在文件参数之前，例如 `tar --exclude=web/.env -cf bundle.tar web`、`rsync -a --exclude=web/.env src/ dst/`、`grep -r --exclude=.env needle web` 和 `rg -g '!web/.env' needle .`。命令检查只识别部分前置选项，其他文件参数及重定向仍会接受凭据检查。
- 服务端拒绝 `proxy`、`fetch` 两种下载路径、`forward`、桌面访问、远程服务和工作区管理、升级、回滚和清理备份。受限命令的常见 HTTP(S) 和 ALL 代理变量置空，仍能直接联网。
- 受限调用方只能列出、读取和终止该令牌在同一工作区创建的受限任务。轮换令牌保留权限，但会停止正在运行的命令、任务和传输，新令牌看不到旧任务。只想延长有效期时用 `policy renew`，不会中断运行。受限命令的执行审计省略命令正文，任务数据和输出仍可能包含敏感信息。
- 受限命令检查拒绝前台执行或后台任务启动时，机主可在服务数据目录的 `audit/YYYY-MM-DD.jsonl`（UTC 日期）中查看 `detail.diagnostic`。其中记录首条拦截规则、预设的脱敏片段和从 1 开始的行号。行号相对于命令正文 `command`（含 `--script`）、解释器标准输入 `stdin` 或环境变量值 `environment`。例如 `stdin` 第 3 行的 `date_call` 和 `date()` 表示匹配到该调用形式。审计不保存脚本原文，调用方仍收到原有拒绝提示和退出码 102。

**现场配置**　新建专用 Unix 开发容器可用 `agent-cli-x init --development --workspace proj=/work`，只允许一个显式项目目录。该选项采用下方开发模板，用项目只读规则替代模板中全局的 `**/.env` 禁止项。添加其他工作区前需复核它们的路径策略。普通 `init` 保留严格默认值和全局禁止项。程序不会根据容器名称或 IP 猜测权限。

已有实例请先更新被控端 CLI 和服务，在原 `config.toml` 中编辑或追加以下配置。不要用 `init --force` 迁移。每个工作区最多一个 `default = true`。关闭读取时改为 `read_project_env = false`。切换至严格预设时也要关闭或删除该项。

```toml
[policy.profiles.development]
workspace = "proj"
preset = "developer"
default = true
read_project_env = true
upload = true
download = false

[[policy.paths]]
path = "proj:**/.env"
allow = "r"
```

如果 `deny_paths` 中还有 `**/.env`，上面的只读规则无法覆盖它。需要读取时先核对其他工作区，为仍需保护的每个工作区保留明确的禁止项，例如 `other:**/.env`，再调整全局禁止项。路径规则也会影响完整权限令牌的文件接口。`info B` 中的 `read_project_env` 仅代表令牌授权，具体文件仍需通过路径检查。

修改后运行 `agent-cli-x serve --check`，路径或沙箱配置变更需重启服务。用 `agent-cli-x token add build --restricted --workspace proj` 签发，或用 `agent-cli-x token set build --profile development` 将新配置应用到已有令牌。用 `agent-cli-x token set build --preset strict --workspace proj` 单独收紧。工作区、预设和各项开关在签发时保存，编辑模板和续签不会更改这些值。旧普通受限令牌按严格预设处理，旧沙箱令牌保留沙箱要求。切换沙箱或项目环境文件读取权限会隔开相应的任务记录。

**严格与开发预设的边界**　命令匹配可能误判或漏判，无法检查磁盘上已有程序的内部行为。Shell 仍以服务账号权限运行，可以访问工作区以外的路径，项目文件、日志和程序输出也可能包含日期和主机信息。此模式不提供系统级隔离、断网或防泄漏保证。

**开发临时目录清理**　在 0.0.45 及以上服务端，管理员可在 `[policy]` 下、各子表之前设置 `developer_cleanup_dirs = ["proj:build/venv"]`。默认列表为空。必须使用带工作区名的精确路径和正斜杠，不能填工作区根目录、通配符或上级目录。执行 `agent-cli-x serve --check` 检查后重启服务。

开发令牌可执行 `agent-cli-x rm B proj:build/venv -r` 将指定目录整体移入回收站。此授权允许一并移走命中内置时区规则（`localtime`、`timezone`、`zoneinfo`）和全局 `deny_paths` 中原文为 `**/*.pem`、`**/*.key` 的子项。只指定可丢弃的目录，匹配上述规则的真实密钥也会被移走。仍逐项检查其他禁止规则（含限定工作区的规则）和删除权限。读取、单文件删除、其他目标、严格及沙箱令牌、同步和永久删除均不适用。使用此例外时必须有可用的回收站和有效的当前配置，不会退回复制受保护文件。保留操作 ID 供管理员恢复。

**Linux 发布与排障**　Linux 普通受限任务优先使用登录环境 PATH 中的绝对目录，再按顺序补上服务启动时 PATH 中缺失的绝对目录。合并时去重并跳过空项、相对路径和包含上级目录引用的路径。显式指定的 `--env PATH=...` 仍然优先，沙箱继续使用固定 PATH。普通 `--restricted` 保留服务账号的 HOME、PATH、工具和配置路径，便于 Git、Python 和用户级 sshctl 继续工作。进程从空环境开始，不自动传入其他服务密钥、Agent 状态变量或 SSH 代理套接字。普通受限模式和沙箱模式均继承服务进程的 TZ 和 TZDIR。未设置 TZ 时使用所在容器或系统的时区。沙箱在 /etc/localtime 存在时将其只读挂载，挂载范围外的自定义时区文件仍不可用。升级前请检查脚本是否依赖自定义环境变量。禁止用 `--env` 覆盖 TZ 或 TZDIR。查询下游时可用 `"$sshctl" exec target -- 'date; hostname'`，本机展开和后续本机命令仍受检查。程序仍能读取真实时间，应用输出和下游日志的时间戳保持原样，方便排障。

## Linux 命令沙箱

专用构建工作区可用 `--sandbox`，同时保留受限检查。需要 Linux、支持用户命名空间和 `--disable-userns` 的 /usr/bin/bwrap，以及切换到独立非 root UID 和 GID 的权限。不要为此给现有服务提权。项目应独占一个目录，上级目录由可信账号管理。执行用户需要能够逐级进入目录，且对项目及服务端创建的文件具备所需权限。请将凭据、敏感文件、套接字及其他挂载移出项目和系统工具目录。

已有工作区 `proj` 时，在机主的 config.toml 末尾追加以下配置。两个示例 ID 应替换为专用账号和组的实际编号。网络必须明确选择，`none` 使用独立网络命名空间，`inherit` 继承服务网络，包括回环访问。可选的 CPU 秒数和虚拟地址空间上限按进程生效，总量限制请使用 cgroups。

```toml
[policy.sandboxes.proj]
uid = 12001
gid = 12001
network = "none"
# cpu_seconds = 300
# address_space_mb = 4096
```

同时升级本机 CLI 和运行中的服务，执行 `agent-cli-x serve --check`，重启服务加载策略。按需选择签发或修改令牌，分享前先用新令牌试运行。

```bash
agent-cli-x token add worker --sandbox --workspace proj
agent-cli-x token set worker --sandbox --workspace proj
```

受限模板也可设置 `sandbox = true`。令牌记录必须使用沙箱，服务启动时加载对应工作区策略。策略缺失、配置回退或启动器失败时，沙箱命令无法执行。已运行的任务沿用原设置。用 `info B` 查看沙箱要求，后台任务用 `job logs B ID --follow` 确认结果。

每条 sh/bash 命令将项目挂载到 `/work`，使用全新的 HOME 和 /tmp、独立的 PID、IPC 和 UTS 命名空间及只读系统工具，清除 Linux capabilities 并禁止提权。个人 Git 和 sshctl 配置不会挂入。额外环境变量只接受 CI、NODE_ENV、RUST_LOG、CARGO_TERM_COLOR、PYTHONDONTWRITEBYTECODE。文件接口仍以服务账号执行并沿用路径检查。Shell 可访问挂载项目内执行用户有权访问的文件，包括文件接口排除的路径，因此整个项目的内容都应适合授权给该用户。

## 安全与权限

- 适用于你管理的机器和可信网络。连接使用 TLS 并固定服务端指纹，调用需要令牌。
- 文件接口经过工作区、拒绝列表以及按路径配置的读写权限检查。工作区与访问规则保存在 `~/.agent-cli-x/config.toml`。可用 `AGENT_CLI_X_HOME` 指定配置目录。
- 未启用沙箱时，`exec` 以运行 `serve` 的系统用户权限执行。工作区规则只检查文件接口和工作目录，Shell 命令的隔离由系统权限负责。需要强隔离时，使用独立的低权限系统用户，并配置文件系统权限。
- 写入、编辑和上传会保留备份，文件删除默认使用系统回收站。请求写入 `~/.agent-cli-x/audit/`，记录来源 IP 和调用令牌名称。
- 从 0.0.46 起，`serve` 默认保留当天和之前 29 天的审计文件，按 UTC 日期计算。服务启动时和每天 UTC 零点按文件名删除更早的 `YYYY-MM-DD.jsonl`，包括升级前生成的文件。需要调整时，在启动新版前于 `[policy]` 下设置 `audit_retention_days`，设为 `0` 可保留全部文件。文件备份、任务输出和服务日志的保留期限不变。

[配置字段](reference.md#configuration) · [安全模型](reference.md#security-model) · [退出码](reference.md#exit-codes)
