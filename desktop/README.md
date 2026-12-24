# agent-cli-x 桌面版

基于 [MyGo](https://mygo.run/zh) 的 Windows 桌面端，产物是免安装的单个 exe。业务都由内嵌的同版本 `agent-cli-x.exe` 完成，这里只有界面、托盘、通知和首次设置。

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
| `update.go` | 免安装版更新自己 |
| `audit.go` `pair.go` `skills.go` `settings.go` | 审计日志、配对命令、AI 助手技能、偏好 |
| `i18n.go` `frontend/en.js` | Go 与页面的英文词典、语言选择 |
| `frontend/` | 静态页面，无需构建 |
| `tools/genicon` | 生成图标 |
