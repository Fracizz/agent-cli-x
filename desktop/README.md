# agent-cli-x 桌面版

基于 [MyGo](https://mygo.run/zh) 的 Windows 桌面端，产物是免安装的单个 exe。业务都由内嵌的同版本 `agent-cli-x.exe` 完成，这里只有界面、托盘、通知和首次设置。

## 启动设置

完成本机设置后，进入「设置 → 常规」。开启「开机运行本机服务」会以当前用户注册 Windows 开机任务，重启后无需登录即可运行 `serve`。关闭开关会删除任务，当前服务继续运行。此处只管理本机服务，不变更防火墙或 Hub。启动任务损坏时可点击「修复」。仅在需要用户界面时开启「登录后自动打开」，托盘随登录启动。

开机任务处于非交互会话。截图等桌面操作仍要求服务运行在已解锁的用户会话中。首次验收时，重启后停在登录画面，从另一台已配对的机器查询本机状态，再登录并核对「本机诊断」。

## 桌面版更新

在设置中检查更新并确认。下载进度在原弹窗展示，SHA256 校验通过后，同一 EXE 启动独立的 MyGo 原生窗口，显示文件替换和重启进度。进度窗口首帧就绪后才替换程序，新版主页面加载完成后自动关闭。两分钟内未收到就绪通知会提示检查主窗口。仍然只需分发单个 EXE。

## 连接与恢复

两台机器都加入同一 Hub 后，被访问方可在 Hub 页开启中继。添加机器时勾选“仅通过 Hub 连接”可在无法直连时完成配对。已登记普通地址的机器仍优先直连，查看机器详情可确认本次连接是否经 Hub 中继。参见[自部署 Hub](../docs/reference.zh-CN.md#自部署-hub)。

- “邀请访问本机”默认授权 4 小时，也可选 8 小时或长期。“给谁用”可以留空，对方连接前显示“等待连接”，配对后显示来源 IP，下方显示对方电脑名。每份邀请都能在“访问权限”单独撤销或重新签发。重新签发保留原来的借道限制和授权类型。
- “添加机器”的名称留空时用对端 IP 登记，卡片下方显示电脑名。手填名称优先。旧版 CLI 配对时可能没有上报电脑名，访问方信息以最近的成功访问记录为准。
- 在“添加机器”粘贴新邀请，指纹匹配时可更新原连接并保留名称和备注。也可以右键指定机器，选择“更新邀请”。指纹变化时先与对方核对新指纹。单向连接成功后，可选“邀请它访问本机”，由对方接受邀请后建立双向访问。
- 右键在线机器选择“检查同步冲突”，填写上次同步的对端路径并选择原本机目录。界面用 `sync --pull --dry-run` 只读检查，按默认忽略规则列出最多 30 项冲突。请手动合并后复查。没有历史同步记录时无法判断双方是否都修改了文件。

## 开发

需要 Go 1.27.3 以上和 WebView2 Runtime（Windows 11 自带）。

```powershell
cd desktop
$env:AGENT_CLI_X_BIN = "$PWD\..\target\release\agent-cli-x.exe"   # 指定 CLI，此时不安装、不改 PATH
$env:AGENT_CLI_X_HOME = "D:\tmp\acx-dev"                            # 独立配置，不碰本机真实配置
go run .
go test ./...
```

`go build -tags e2e` 带上 MyGo 自动化插件，设置 `MYGO_AUTOMATION=<socket 路径>` 后可用 `mygo-automation` 截图和执行脚本；路径不能超过约 100 个字符。

## 打包

```powershell
powershell -ExecutionPolicy Bypass -File desktop\scripts\build.ps1
```

产物在 `build/dist/`：`agent-cli-x-desktop-v<版本>-x86_64-windows.exe` 和对应的 `.sha256`。推送 `v*` 标签时，发布工作流会用同一次构建的 CLI 打包并随 Release 发布，应用内更新读取的就是这两个文件。

## 目录

| 文件 | 职责 |
|---|---|
| `main.go` | 入口：单实例、窗口、托盘 |
| `service.go` | 页面可调用的全部方法（`Desk`）及参数检查 |
| `cli.go` | 以子进程调用 CLI、解析错误 |
| `monitor.go` | 定期查询机器，发现掉线、恢复和任务结束 |
| `relation.go` `hub.go` | 单向 / 双向访问关系，Hub 的加入与运行 |
| `install.go` `sys_windows.go` | 放置和更新 CLI、用户 PATH |
| `update.go` `update_window.go` | 免安装更新与跨进程原生进度窗口 |
| `audit.go` `pair.go` `skills.go` `settings.go` | 审计日志、配对命令、AI 助手技能、偏好 |
| `i18n.go` `frontend/en.js` | Go 与页面的英文词典、语言选择 |
| `frontend/` | 静态页面，无需构建 |
| `tools/genicon` | 生成图标 |
