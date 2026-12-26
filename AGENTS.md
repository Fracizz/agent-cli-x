# agent-cli-x 开发约定

agent-cli-x 的主要使用者是 AI agent，它的每一行输出都会进入模型上下文，按 token 计费。
**节省 AI token 是本项目的核心设计原则**：新增或修改任何命令、输出、提示语、技能文档时都要遵守下面的规则。

## 输出必须有上限

- 任何可能随数据量增长的输出都要有默认上限，并同时按**行数和字节数**限制；单行也要截断（当前 2000 字符）。
- 被截断时必须：说明省略了多少、怎么拿到其余部分（下一段 `--lines` 范围、`--max`、本地完整日志路径）。不要让 AI 靠猜去重试。
- `--json` 和普通输出使用**同一套上限**；只有显式的 `--full` / 明确的范围参数才能放开。
- 当前默认值（改动前先想清楚 token 成本，并同步 `docs/reference.md` 的 "Output limits"、`docs/reference.zh-CN.md` 的“输出上限”与 SKILL.md）：

  | 输出 | 默认上限 | 代码位置 |
  |---|---|---|
  | `exec` / `job logs` | 头尾各 100 行、各 16KB | `src/client/output.rs` `SINGLE` |
  | 多对端 `exec` 的每个对端 | 头尾各 50 行、各 8KB | `src/client/output.rs` `PER_PEER` |
  | `read`（未给结束行） | 2000 行 / 64KB、单行 2000 字符 | `src/cli.rs` `READ_WINDOW_*` |
  | `ls` | 500 条 / 60KB 条目 JSON（`--max` / `--offset`） | `src/cli.rs` / `src/server/fs.rs` |
| `find` | 200 条（`--max`），按修改时间倒序 | `src/server/fs.rs` |
  | `grep` | 200 条匹配或文件 / 60KB 条目 JSON（含上下文）、单行 300 字符（`--max` / `--offset`） | `src/server/fs.rs` |
  | `sync` 变更列表 / 冲突 | 各 30 条（总数完整给出） | `src/client/transfer.rs` `SYNC_LIST` |
  | `sync` 保持不动 / 无权限的文件 | 各 10 个文件名（另给总数） | `src/client/transfer.rs` `SYNC_AHEAD_LIST` |

- `desktop windows` 默认 50 条 / 32KB 条目 JSON、标题 200 字符（`--max` / `--offset` / `--full`）；`desktop screenshot` 默认最长边 1600 像素 / 1MB PNG，`--full` 仍限制 64M 像素 / 32MB。

- 截断逻辑统一复用 `client::output::HeadTail` / `clip_text`，不要再各自实现。

## 减少调用轮次

一次多余的往返要重发整个上下文，往往比多几行输出更贵。

- 退出码要稳定、语义明确（见 SKILL.md 的退出码表），让 AI 不读错误文本也能判断下一步。
- 错误和提示里直接给出可执行的下一条命令（例如 `继续读取用 --lines 2001:4000`、`请先执行 agent-cli-x peer add`）。
- 能缓存的就缓存（如 `peer list` 缓存 OS/shell），能一次做完的不要拆成多次调用（多对端并行、`cp` 直传、`exec --script`）。

## 输出要紧凑

- 普通输出不加装饰性内容（横幅、表情、重复的标题、成功时的冗长说明）。成功时尽量一行，失败时给原因加下一步。
- 状态与提示走 stderr，数据走 stdout，方便 AI 和脚本分别处理。
- `--json` 只放必要字段，不重复内容（同一份文本不要既在 `stdout` 又在别的字段里）。

## 技能文档（`skills/agent-cli-x/SKILL.md`）

- 篇幅按实际任务需要决定，不设固定的 token 数或文件大小目标。精简时优先去除重复内容，保留影响命令选择、操作安全和失败恢复的关键信息。
- 只写 AI 高频需要的命令、规则和安全约束；低频内容（开机自启、升级细节、配置项说明）放 `docs/reference.md`（README 只做介绍和入门），在 SKILL.md 里一句话指过去。
- 新增功能时先问：AI 不知道它会不会犯错或多走几轮？不会就不写进 SKILL.md。
- SKILL.md 通过 `include_str!` 编进二进制（`agent-cli-x skill`），修改后要重新构建。

## 测试

- 改动输出上限或截断逻辑时，同步更新 `src/client/output.rs` 的单测和 `tests/e2e.rs` 的 `output_limits_save_context`。
- 提交前：`cargo fmt --check`、`cargo clippy --all-targets`、`cargo test`。

## 桌面版（`desktop/`）

- MyGo + 静态页面，产物是免安装的单个 exe，不做安装器。业务一律调用 CLI 的 `--json`，不在 Go 里重写协议；缺能力先补 CLI。
- 远端返回的内容只能作为文本节点插入页面（`ui.js` 的 `h` / `put`），不拼 HTML：页面能调用本机操作。
- 界面文字用中文写在源码里并支持英文：页面用 `tr('…{0}', x)`，英文加到 `frontend/en.js`；Go 用 `T` / `errf`，英文加到 `i18n.go`。漏译、占位符不一致或词典有多余条目时 `TestTranslationsComplete` 会失败。
- 改动后在 `desktop/` 执行 `go vet ./... && go test ./...`；打包用 `desktop/scripts/build.ps1`。

## 发版

- 改版本号时同步 `skills/agent-cli-x/SKILL.md` 的 `metadata.version` 和正文 `Skill version`（单测 `skill_version_matches_package` 校验），以及 `desktop/mygo.json` 的 `version`（`desktop` 的 `TestVersionMatchesCLI` 校验）。
- 每个版本必须同时在 `CHANGELOG.md`（英文）和 `CHANGELOG.zh-CN.md`（中文）写 `## <版本号>` 条目，内容对应。
- 发布工作流用 `.github/scripts/release_notes.py` 合成中英文发布说明；缺任一语言时在构建前失败。本地可先运行 `python .github/scripts/release_notes.py v<版本号>` 预览。
