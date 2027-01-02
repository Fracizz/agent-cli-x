# 更新日志

英文版见 [CHANGELOG.md](CHANGELOG.md)。每个版本两份都要写，发布工作流会合成中英文发布说明。

## 0.0.48

- 新签发的受限令牌默认不能借道使用本机保存的其他机器。受限调用者确有需要时，在 `token add` 或 `token set` 中加 `--allow-relay`。现有受限令牌保留原设置，可用 `token list` 查看，用 `token set NAME --no-relay` 修改。
- 没有 Linux 沙箱且 `exec` 仍可用时，`policy` 会拒绝锁定 `write`，因为命令仍能写文件。请先锁定 `exec`。`policy status` 会提示已处于这种状态的令牌。
- 授予权限或允许借道不再中断运行中的命令、任务和传输，`tokens.toml` 无法解析时也不会中断。自身权限被收回或到期，以及轮换令牌时，它们仍会停止。

## 0.0.47

- 管理员可锁定、临时授予或撤销受限令牌的执行、写入、上传、下载和网络权限。`policy` 还可查看当前权限和审计历史，并为有效的受限配对续期。
- 新签发的命名令牌默认 90 天后过期。授权码默认有效 4 小时，可设置为 1 秒至 90 天。现有永久令牌保留原有效期。Windows 配对窗口支持新版有效期设置。
- Linux 节点可选择强制受限令牌使用沙箱，并批准管理员预设的固定操作。另有独立选项支持在隔离的无根容器内运行沙箱。

## 0.0.46

- 受限命令被拒时，服务端审计新增命中规则、输入来源、行号和脱敏片段。调用方提示和权限保持不变。
- 审计文件默认保留 30 个 UTC 自然日。升级前可在 `[policy]` 下配置 `audit_retention_days` 调整期限，设为 `0` 可保留全部文件。

## 0.0.45

- 管理员可通过 `[policy].developer_cleanup_dirs` 指定可清理的临时目录。即使依赖中包含命中默认规则的时区数据、PEM 文件或密钥，开发令牌也可用 `rm -r` 将指定目录整体移入回收站。
- 默认列表为空。读取、永久删除、严格模式和沙箱权限保持不变，其他禁止规则和删除权限继续生效。使用此例外时必须有可用的回收站，并保留操作 ID 供管理员恢复。

## 0.0.44

- 签发受限令牌时可选择严格、开发或 Linux 沙箱预设。现场管理员可按工作区设置默认预设，调整上传、下载和项目环境文件读取权限。Windows 邀请窗口会显示预设与权限。
- 新建专用 Unix 开发容器可使用 `init --development`。服务端路径规则允许时，开发令牌可读取单个项目 `.env` 文件，Linux 还支持在 sh 或 Bash 中前台独立执行 `cat`。请将敏感凭据放在共享工作区之外。只有 Linux 沙箱提供操作系统级隔离。
- 受限命令检查可识别 tar、rsync、grep 和 rg 的常用项目文件排除写法，继续检查其他文件参数、重定向和服务凭据访问。
- 使用新配置前请先升级签发端 CLI 和服务端。旧的普通受限令牌采用严格预设，原沙箱令牌保留沙箱要求。执行 `token set NAME --profile PROFILE` 可应用现场配置，续签保留原权限。

## 0.0.43

- Linux 受限前台命令和后台任务在登录脚本重写 `PATH` 后仍能找到已安装的 `sshctl` 等工具。查找时优先使用登录环境的目录，再补入服务环境中缺少的绝对目录，跳过重复项、空项、相对路径和包含 `..` 路径段的目录。
- 保留显式指定 `PATH` 和沙箱固定路径的原有行为。

## 0.0.42

- 受限命令和后台任务会拒绝常见的本机主目录探查、读取凭据、导出 SSH 主机清单和向敏感路径重定向输出的操作。文件接口增加了对凭据文件和 Shell 历史记录的保护。
- 已安装的 Git 和 sshctl 仍可使用已有凭据。带引号的下游命令和本机操作分开检查，保留对 `.env.example` 等项目模板的访问。
- 命令文本检查可能遗漏动态生成的路径和磁盘上的程序。受限命令仍以服务账号运行。需要操作系统隔离时请使用 `--sandbox`。

## 0.0.41

- Linux 受限命令和后台任务继承服务时区，保留开发工具路径，过滤无关服务环境变量。支持带引号的 sshctl 命令查询下游主机，继续检查本机展开和常见主机信息查询。
- 新增可选 Linux 命令沙箱，通过 `token add/set --sandbox --workspace NAME` 和 `[policy.sandboxes.NAME]` 启用。Bubblewrap 使用独立非 root 身份、项目挂载、全新的主目录和临时目录，支持配置网络与进程资源上限。沙箱启动失败时禁止回退到服务账号执行。
- 现有受限令牌仍以服务账号执行，升级前请核对自定义环境变量依赖。沙箱任务应使用不含凭据的独立项目目录。程序仍能读取权限范围内的项目文件和真实时间。

## 0.0.40

- 受限令牌可识别更多本机时间查询，包括 JavaScript 的 `Date()` 和 Python 的 `time.asctime()`。减少源码搜索、固定日期转换和常用下游命令的误拦，继续检查本机 Shell 展开。受限模式仍默认关闭，不提供命令沙箱。
- `peer list` 和 Windows 桌面版显示受限工作区。权限变更后用 `info` 刷新，清除缓存的主机信息。受限邀请使用随机别名，签发端显示本机路径和批量传输权限。
- 受限文件操作保留操作 ID，方便机主恢复，不再提示调用方执行无权使用的回滚或清理命令。桌面版隐藏不可用的升级和重启操作。
- 内置技能说明要求用户明确提及或授权使用 agent-cli-x。

## 0.0.39

- CLI 和 Windows 桌面版支持通过安全 WebSocket（`wss://`）加入 Hub。CLI 使用 `hub join` 和 Hub 接入密钥，桌面版可以粘贴邀请命令。
- Hub 可部署在免费 Cloudflare Workers 上，使用 SQLite Durable Object 和 `pages.dev` 域名。参见 [Cloudflare Pages Hub 部署说明](https://github.com/Fracizz/agent-cli-x/blob/v0.0.39/docs/reference.zh-CN.md#cloudflare-pages-hub)。
- 客户端仍优先直连。直连失败且对端开启入站中继时，可自动回退到 Hub 中继。中继连接继续校验配对时登记的证书指纹和令牌。

## 0.0.38

- 在 `token add` 或 `token set` 中加 `--restricted`，或在 Windows 桌面版邀请窗口勾选“受限模式”，即可为具名令牌启用限制。已有令牌权限不变，可用命名模板分别设置上传和下载权限。
- 受限令牌的文件操作限于一个工作区，隐藏主机详情和其他调用方的任务，禁用代理、代下载、端口转发、桌面访问和远程管理。
- 保留通用命令执行能力。被控机会检查命令、脚本、解释器输入和后台任务中的常见本机时间、时区、身份和网络查询，允许 `ssh target date` 等下游查询。这些检查用于防误操作，不提供系统级隔离。

## 0.0.37

- 自动生成配对邀请时排除可识别的代理网卡，保留 VPN 和 Hyper-V 外部交换机地址。
- 配对前跳过重复地址和调用端本机的非回环 IPv4。没有可用地址时，CLI 和桌面版会提示改用可达 IP 或 Hub 中继。证书指纹校验保持不变。

## 0.0.36

- Windows 多网卡配对优先选择 Hyper-V 外部交换机的局域网地址，降低 VPN 网卡和 /32 地址的优先级。
- CLI 和桌面版邀请可附带最多三个同端口备用 IPv4。连接失败时依次尝试，所有地址均在发送令牌前校验同一证书指纹，仅保存成功连接的地址。指纹不符或授权失败时立即停止。
- 对方使用旧版客户端时，可在桌面版点选单个地址复制，或移除邀请末尾的 `--fallback` 及其参数。

## 0.0.35

- 桌面版导航改回左侧菜单，分为“远程机器”和“本机”两组。设置、更新和本机状态固定在底部。
- 移除桌面版机器页的顶部横幅，机器列表更靠前。“添加机器”“邀请访问本机”和“刷新”移到右上角。

## 0.0.34

- 移除桌面端各页重复的标题和说明，为页面内容腾出空间。活动页和任务页的筛选与刷新放在同一行。

## 0.0.33

- 桌面版机器页改版：顶部横幅汇总状态，可切换卡片、列表和关系图，选择会保存。
- 桌面版升级单台机器前一律先确认，因为对方服务会重启，正在执行的前台命令会中断。
- `fetch` 可以保存到不支持硬链接的磁盘，例如 exFAT、FAT32 的 U 盘。此前下载完成的文件会被删除。无法生成目标文件时，会保留已校验的下载并在错误信息中给出路径。
- `fetch` 下载较慢时，每 30 秒在 stderr 输出一行进度。

## 0.0.32

- 在「设置 → 关于 Agent CLI X」中查看桌面版和命令行版本、一键复制版本信息或检查更新。复制内容不包含本机 CLI 路径。
- 可直接打开项目主页、使用文档、版本发布和问题反馈页面。文档语言跟随界面语言。

## 0.0.31

- Windows 桌面界面改用 MyGo 原生绘制，免安装 EXE 内置同版本 CLI，无需 WebView2。
- 机器管理、配对、访问授权、Hub 连接和任务操作使用原生控件。可用 Ctrl+K 快速跳转，查看设备关系图和健康诊断。
- 首次设置时，开机运行及防火墙配置、AI 技能安装改为手动勾选。已有配对保留，原网页中保存的布局和跳过引导偏好可能需要重新选择。

## 0.0.30

- 新增 `fetch`，支持通过代理或对端下载、断点续传、重试和 SHA-256 校验。
- 新增 `--smart` 日志摘要和任务日志增量读取，细分任务结束状态，提示本地日志写入失败并保留重复行次数。
- 按场景组织命令帮助，更新内嵌技能文档，说明如何取回完整输出。
- 支持 Hub 中继，补充部署示例和桌面端连接诊断。Windows 桌面版同步内嵌同版本 CLI。

## 0.0.29

- Windows 桌面版更新时使用独立原生窗口，显示程序替换和重启进度，新版就绪后自动关闭，未完成时保留结果。
- 设置页可分别控制开机运行本机服务和登录后打开托盘。诊断可识别已停用的开机触发器和需要登录的任务。
- 邀请默认有效期改为 4 小时。配对时可用 IP 和主机名识别机器，更新邀请时保留已有设置。

## 0.0.28

- 新增 Windows 桌面版（`agent-cli-x-desktop-v*-x86_64-windows.exe`）：内嵌 CLI 的单个 exe，免安装。可以查看哪些机器在线，粘贴一条命令完成配对，跟踪后台任务，查看其他机器对本机做过什么并撤销文件改动，用列表或关系图显示机器之间是单向还是双向访问，加入 Hub 或在本机运行 Hub，用一次 UAC 修好开机自启和防火墙。常驻托盘，机器掉线或任务结束时通知。界面支持中文和英文。
- 新增 `autostart status|enable|disable`，管理 Windows 开机自启任务，不用再粘贴 PowerShell；`enable --firewall` 用同一次 UAC 放行入站连接。`doctor` 会提示使用它。加 `--hub` 可以同样管理 `hub serve`，Windows 机器因此也能运行 hub。
- `info --json` 新增 `reverse`：对端能否反过来访问本机、使用哪个令牌（双方都需要 0.0.28）。
- 在已加入 hub 的机器上执行 `hub invite`，会给出那个 hub 的加入命令。
- `peer add` / `peer set` 的 `--token -` 和 `hub join` 的 `--key -` 从 stdin 读取凭据，不出现在进程列表里。
- `rollback @local <op_id>`：撤销调用方在本机做的一次改动。

## 0.0.27

- 支持 macOS：提供 Apple 芯片和 Intel 的预编译版本（`aarch64-macos`、`x86_64-macos`），Mac 对端可以用 `self-update` 和 `upgrade --latest`。macOS 上 `rm` 把文件移入废纸篓，`rollback` 和 `purge` 无法自动处理，需在废纸篓中手工还原或删除。`doctor` 暂不检查开机自启。
- 修复：调用方读得慢时（大量 `exec --full` 输出、网络慢），命令退出 2 秒后，末尾的输出可能被静默丢弃。

## 0.0.26

- 新增 hub：给 IP 会变的机器用的地址簿。在一台地址固定的机器上运行 `hub serve`，用 `hub invite` 打印其他机器要执行的 `hub join` 命令。加入后，该机器的 `serve` 在启动时以及地址变化后 10 秒内上报地址。已登记的对端连不上，或其地址已被别的机器占用时，调用方向 hub 查询，在新地址上核对登记的证书指纹，更新 `peers.toml` 并执行一次命令，stderr 提示一行（`B moved 旧地址 -> 新地址`）。
- hub 只保存证书指纹、机器名和地址：不接触对端令牌，流量也不经过它。机器用自己的 TLS 私钥证明指纹，因此只能登记自己。hub 不可用时，地址没变的对端照常使用。
- `hub status` 和 `doctor` 显示 hub 是否可达，以及它记录的本机地址。调用方和换地址的机器都需要 0.0.26；不执行 `hub join` 时行为不变。

## 0.0.25

- `upgrade --latest` / `self-update` 不再因下载慢或卡住而无限等待：发布包下载 30 秒收不到数据或总计超过 5 分钟即停止，说明已下载多少，并建议改用 `agent-cli-x proxy <peer> -- ...` 或 `--binary`。下载较慢时每分钟在 stderr 报一次进度。错误信息给出发布包地址，而不是 GitHub 跳转后很长的签名地址。

## 0.0.24

- `sync --pull`：把对端目录的改动取回本地目录（只传有变化的文件；被覆盖或删除的本地文件备份在 `~/.agent-cli-x/sync-backup/`，保留 7 天）。
- `sync` 记录每次同步并做三方比对：只在接收一侧改过的文件保持不动并提示，两侧都改过的是冲突（退出码 105，什么都不改）。`--force` 让接收一侧与发送一侧一致。0.0.24 之前的对端仍可普通推送，并提示它检测不到自己一侧的改动。
- `exec --out <文件>`：命令的 stdout 完整写入本地文件（不截头尾），屏幕上只有一行汇总，例如 `exec B --out fix.patch "git diff"`。
- `info` 列出 AI 编程命令行工具（`codex`、`claude`、`gemini`）；README 说明如何把任务委派给对端上的 agent。
- Agent 指南（`SKILL.md`）精简到约 4KB（原约 7KB）。

## 0.0.23

- `sync <peer> <本地目录> <目标> [--delete] [--dry-run]`：本地目录增量同步到对端。对端比对清单（路径、大小、sha256），只上传新增或变化的文件；遵守 `.gitignore`，跳过 `.git`。`--delete` 删除对端多出的文件，但任一端 `.gitignore` 忽略的不删；上传与删除是同一次操作，可一次 `rollback`。总数之后最多列出 30 条变更路径。
- `forward <peer> <端口|本机:对端>... [-- <命令>]`：在本机 `127.0.0.1` 访问对端回环地址上的端口（开发服务、调试器、数据库），命令运行期间或直到停止。默认允许，对端可用 `[policy] port_forward = false` 关闭。
- `exec --stdin <文件|->`：把本地数据（最多 8MB）作为远端命令的标准输入。走新接口，旧版本对端返回 113，不会悄悄忽略输入。
- Windows 对端：探测 POSIX 工具（WinuxCmd、uutils coreutils、busybox、Git for Windows、MSYS2）并追加到 `exec` 的 PATH（`posix_tools = "path"`）；`"full"` 让 PowerShell 里的 `ls`、`cat`、`rm`、`cp`、`mv`、`sort`、`find` 等也指向它们。多调用程序会为每个子命令建硬链接。`peer list` / `info` 显示 `pwsh+tools` / `pwsh+posix`。
- Windows：`--shell bash` / `sh` 使用 Git Bash 或 MSYS2，不再误用 WSL 的 `System32\bash.exe`；每次 `exec` 都能看到 `serve` 启动后才写进注册表的 PATH。
- Linux：`exec` 使用登录 shell 的环境（`~/.profile` / `~/.bashrc` 里的 PATH：nvm、rustup、Go 等），启动时采集一次（`login_env = true`）。
- `info` 列出已安装的常用开发工具（git、rg、python、node、cargo、go、docker 等）。
- 对端版本过旧、不支持的命令改为退出码 113（unsupported）并给出 `upgrade` 命令，原为 103。
- Windows PowerShell 5.1 中经管道传给原生程序的输出不再带 BOM。
- 新增 Linux aarch64（musl）预编译版本，`upgrade --latest` / `self-update` 会自动选用。
- `init` 生成的配置包含 `login_env`、`posix_tools`、`port_forward`，旧版本读不了这样的 `config.toml`，重新初始化后不要再降级。

## 0.0.22

- 从 GitHub Releases 在线升级：`upgrade <peer> --latest` 按对端系统/架构下载最新版本，校验 sha256 后部署（已是该版本的对端跳过）；`self-update [--check]` 对本机做同样的事。
- 新版本提醒：后台进程每天刷新一次缓存的最新版本号，之后的下一条命令在 stderr 给出一行提示（每个新版本只提示一次）。设置 `AGENT_CLI_X_NO_UPDATE_CHECK=1` 关闭。下载遵循 `HTTPS_PROXY`。

## 0.0.21

- `proxy <peer> -- <command>`：运行本地命令，其 HTTP(S) 流量经对端网络出网，用于下载慢的发行包和依赖（npm、pnpm、pip、cargo、HTTPS 上的 git、curl）。透传命令退出码，stderr 一行汇报连接数与字节数。
- 默认关闭：对端所有者设置 `[policy] net_proxy = true` 并重启 `serve`。回环、链路本地及对端自身地址默认拒绝，除非 `net_proxy_local = true`；`--no-relay` 的 token 被拒绝；每个目标都写入审计日志。
- `init` 现在会写入 `net_proxy = false`。0.0.21 之前的版本读不了含 `net_proxy` 的 `config.toml`，不要用旧二进制 `upgrade` 这样的对端。

## 0.0.20

- 授权码：本机签发的授权码全部过期且没有永久调用方 token（默认 token 不算）时，`serve` 以退出码 0 自行停止，机器不再暴露，服务管理器也不会拉起。到期前用 `token rotate <name>` 续期以保持运行。

## 0.0.19

- 添加第二个工作区且未指定 `--default` 时，`workspace add` 会把原先唯一的工作区保留为默认（写入 `default_workspace`）。
- 一次性授权：在从未初始化的机器上执行 `token add <name> [--code]` 会先按默认值运行 `init`（JSON：`"initialized": true`）。本机 `serve` 未运行时 `token add` / `token rotate` 给出警告（JSON：`"serve": "not_running"`）。
- 防火墙开箱即用：`serve` 启动时检查一次入站规则，缺失时若以管理员/root 运行则自动添加（Windows：按程序规则 `agent-cli-x`；Linux：在 ufw/firewalld 放行监听端口），否则打印一行要执行的命令（后台启动器走 stderr，JSON：`firewall`、`firewall_hint`）。`AGENT_CLI_X_FIREWALL=off` 关闭此行为。
- `firewall status|open|close`：查看、添加（Windows 交互终端会请求 UAC；Linux 需 root）或移除 agent-cli-x 添加的规则。
- `set-port` 回收防火墙规则：切换后移除 agent-cli-x 为旧端口添加的规则（Windows：已有按程序规则时移除旧的按端口 `agent-cli-x` 规则；Linux：只动 agent-cli-x 自己放行的端口）；切换被回退或过期时移除新端口的规则。

## 0.0.18

- 工作区开箱即用：未配置任何工作区时，用户主目录（`%USERPROFILE%` / `$HOME`）作为工作区 `home`（读写）提供，刚初始化并授权的机器即可直接使用。
- `workspace add [peer] <name> <dir> [--default] [--allow rcud]` / `workspace remove [peer] <name>`：在本机或（任意已授权调用方）在对端注册、移除工作区。编辑 `config.toml` 时保留注释，按 `serve` 的规则校验，并重启 `serve` 生效。
- `stop [--force]`：停止本机 `serve`（仅本机）；等待端口关闭，未运行时退出码 0，后台任务继续运行。
- `PATH` 中找不到 Windows PowerShell 5.1 时从 `%SystemRoot%\System32\WindowsPowerShell\v1.0` 启动（之前 `exec` 报 `program not found`）。
- 机器没有工作区时错误更清晰（退出码 102 并给出 `workspace add` 命令；若 serve 以上一份正确配置运行，同时给出配置错误）。

## 0.0.17

- 配对相关命令（`init`、`whoami --pair`、`token add/rotate`）在系统路由经过 VPN/代理 TUN 时不再选中其地址：本地网卡按网关、适配器类型和名称排序。其他候选 IP 打印在 stderr（JSON：`other_ips`）。

## 0.0.16

- 授权码：`token add <name> --code [--ttl 4h|8h]` 签发临时的完全访问 token（默认 4 小时，可选 8 小时）。过期授权码以退出码 101 拒绝并提示续期；`token rotate <name> [--ttl ...]` 续期。`token list` 显示到期时间。

## 0.0.15

- `peer list [query...]` 按名称、节点名、IP:端口、系统或备注的不区分大小写子串过滤对端（多个词须全部匹配）；无匹配时退出码 1。同样适用于 `--json`。

## 0.0.14

- 识别不含 NUL 字节的二进制文件（前 8KB 中异常控制字符超过 5%），`read` 返回 `get` 提示而不是乱码，`grep` 跳过它们。GBK 等非 UTF-8 文本仍按文本读取。

## 0.0.13

- `edit` 找不到精确文本时退回容错匹配（行尾空白、智能引号、破折号、特殊空格）；只替换匹配到的片段，结果带 `fuzzy: true`。
- 对端对同一文件的 `write`、`edit`、`rm` 串行执行，并发编辑不再互相覆盖。
- `write` 总会创建缺失的父目录；`--mkdir` 保留为隐藏的空操作。
- `read` 支持多个路径（按文件指定范围：`path#START:END`），共享一个 2000 行 / 64KB 窗口；`--json` 返回 `{files, skipped}`。
- 对图片执行 `read` 会下载到本地临时目录并打印路径；其他二进制文件在错误中给出 `get` 命令。

## 0.0.12

- 新增原生 Windows 桌面观察：`desktop windows` 与 `desktop screenshot`，受 `policy.desktop_capture` 控制并在 `info` 中报告。
- 支持标题过滤、窗口 ID 和物理像素区域；PNG 截图直接传到本地文件，无需远程截图脚本或图片文件。
- 窗口列表和截图尺寸默认有上限，支持分页和显式 `--full`。桌面锁定或不可用时给出可操作的错误。
- Windows 桌面像素转换兼容当前 Rust 工具链的严格 Clippy 检查。0.0.11 的发布构建在发布前已取消。

## 0.0.10

- 本地对端备注：`peer add --remark` 与 `peer set --remark`；`peer list` 和 `info`（含 JSON 输出）显示备注。
- 备注可离线编辑，重新注册对端时保留，用 `--remark ""` 清除。备注限一行、300 字符（1200 UTF-8 字节）。

## 0.0.9

- `find <peer> '<glob>' [dir]` 按文件名列出文件，最新的在前（不含 `/` 的模式匹配任意深度）；默认 200 条（`--max`）。
- `grep` 新增 `-C/-A/-B N` 上下文行、`-l`（只列匹配文件）和 `-c`（每个文件的匹配数）；上下文行计入 60KB 预算。
- `edit --edits <file|->` 按顺序应用 JSON 数组 `[{"old","new","all"?}]`，全部成功或全部不改。
- 包含 0.0.7/0.0.8 中 `ls` 与 `grep` 的 `--offset` 分页。

## 0.0.8

- `serve` 默认以脱离终端、无窗口方式启动，确认就绪，写文件日志并保留原有启动错误码。调试和服务管理器使用 `serve --foreground`；已有的计划任务/systemd 启动命令需加上它。`--background` 保留为默认行为的显式别名。

## 0.0.7

修复安全的文件恢复、进程托管和有界的 agent 输出。

- 回滚前重新检查真实路径和 CRUD 权限，拒绝经父目录符号链接逃逸。
- 按系统标识识别回收站条目，同一路径多次删除不会还原或清除另一个版本。
- stdout 与 stderr 关闭后仍继续执行命令超时和后台任务终止。
- 启动工作线程前先执行 64 连接上限，读取请求体前先认证；大文件上传期间保留认证错误。
- 每次输出截断（包括单行截断）都保留完整日志；普通输出和 JSON 输出共用一套 stdout/stderr 预算。
- 多对端输出超过 8MB 时保留真实的尾部，被拒绝的帧上传及时结束。
- 超长行读取有上限且不阻塞后续行；显式范围过大时给出下载方法。
- `ls` 和 `grep` 增加字节预算和稳定的 `--offset` 分页，JSON 带对应的续读字段，支持 `--full` 放开。
- 最低 Rust 版本与锁定的依赖一致，CI 检查 Rust 1.88。

兼容性说明：

- 从源码构建现在需要 Rust 1.88 或更新版本。
- 旧版或有歧义的回收站记录返回退出码 105，需要在系统回收站中手动处理；备份元数据仍可用。
- 默认命令输出的预算由 stdout 和 stderr 共享。`ls`/`grep` 分页需要对端升级；旧对端仍支持基本命令。

验证：Linux 上 64 个单元测试、12 个端到端测试和 6 个运行时回归全部通过，并通过格式检查、严格 Clippy、发布构建和全部目标的 Rust 1.88 检查。

## 0.0.6

- 面向用户的提示和错误信息改为英文。
- `node_id` 改为 6 位短 ID，节省 token。

## 0.0.5

- 0.0.5 beta 的正式版。
- Windows 包的 `.sha256` 文件改用 LF 行尾，Linux 上可直接 `sha256sum -c` 校验。

## 0.0.5-beta.2

- 监听器关闭不再依赖连回自身（定期检查停止标志），本机防火墙拦截回环连接时，`set-port` 后旧端口也能及时释放。
- `set-port` 确认失败时只显示底层错误的第一句。
- `KillMode` 提示按系统级 / 用户级 unit 给出对应的 `daemon-reload` 命令。

## 0.0.5-beta.1

- `restart`：不替换二进制重启对端 `serve`。`upgrade`/`restart` 先预检配置，有误则拒绝（退出码 109）。
- `set-port`：先在新端口监听，经新端口确认后再切换；连不上自动撤销，无需重启。
- 新增 `peer set --addr/--token` 与 `serve --check`。
- `config.toml` 有误时 `serve` 回退到 `config.toml.last-good` 运行；`info`/`doctor` 提示配置异常。
- 后台任务改由独立的 `job-run` 进程托管，`serve` 重启/升级时继续运行（systemd `KillMode=control-group` 时仍需 `--force`，`doctor` 给出修复方法）。
- Windows 终止进程树时按父子关系逐个结束，修复 Store 版 pwsh 下孙进程残留。
- `upgrade`/`restart` 等待对端重新上线（Windows 对端 150 秒并复查一次；未确认返回 104）。
- 握手失败按原因给出提示；防火墙提示改为推荐按程序放行。
- 输出上限：`exec`/`job logs` 头尾截断，`read`/`ls`/`grep` 默认上限。
- 带 `-` 的标签发布为预发布版本。

## 0.0.4

- `cp` 在两个对端之间经本机流式转发，不落盘；目标端为旧版本时退回本机临时目录中转。
- `purge` 彻底清除一次操作的回收站条目与备份；回收站按 `[since, until]` 时间窗取最早一条。
- `exec --script` 执行本地脚本文件（或 stdin），去 BOM 并统一为 LF。
- `info` 返回 exec 身份、是否提权、features 与调用方限制。
- `token add/set --no-relay`：受限调用方不能在其 `exec` 中再用 agent-cli-x 访问其他节点或管理凭据（防 AI 误操作，不是安全边界）。
- `peer list` 自动补全缺失的系统信息；连不上的对端 24 小时内不再重试。

## 0.0.3

- 多机运维：`serve` 日志、配对与按调用方 token、版本检查、远程 `upgrade`、多对端 `exec` 与 `doctor` 自检。
- `peers.toml` 缓存对端系统、架构和 shell，`peer list` 直接给出，无需再调 `info`。
- 预热 shell 数量按内存决定（每 4 GB 一个，1～4 个）；池子取空后并行补充。
- 路径权限细分为 CRUD（`r/c/u/d`，最具体的规则优先）；`init` 按系统写入预设（系统目录只读、敏感文件禁止访问、危险命令黑名单）。
- `rm` 默认移入回收站（可用 `rollback` 还原）；`--permanent` 彻底删除。
- 修复 `put` 出错时偶发连接被重置。

## 0.0.2

- 默认端口改为 47821；README 建议并给出开机自启配置。
- 预热 PowerShell 池降低 `exec` 延迟（pwsh 往返 520 ms → 170 ms；PowerShell 5.1 约 2.6 s → 0.2～0.9 s）。
- 修复 Windows PowerShell 5.1 下 stderr 被序列化为 CLIXML、`put`/`write --mkdir` 回滚后残留空目录、`job kill` 未等任务结束就返回；新增 `init --json`；文档补全退出码 107/108/109。

## 0.0.1

agent-cli-x 首个公开版本：让多台机器上的 AI agent 互相执行命令、读写文件。

- 单个二进制；TLS 证书指纹固定加 token 认证。
- `exec` 流式输出、超时杀进程树；`ls`/`read`/`write`/`edit`/`rollback`；`put`/`get` 传输；`grep`；后台任务；机器 `node_name`/`node_id`。
- 工作区边界、黑名单目录与命令、备份与审计日志；附带 Agent Skill。
