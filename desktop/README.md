# agent-cli-x 桌面版

基于 [MyGo](https://mygo.run/zh) 的 Windows 桌面端，产物是免安装的单个 exe。业务都由内嵌的同版本 `agent-cli-x.exe` 完成，这里只有界面、托盘、通知和首次设置。

## 连接与恢复

- 在“访问权限”查看临时授权的剩余时间，随时撤销或重新邀请。重新邀请会使旧令牌失效，保留借道限制。临时授权可以重新选 4 或 8 小时。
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
| `update.go` | 免安装版更新自己 |
| `audit.go` `pair.go` `skills.go` `settings.go` | 审计日志、配对命令、AI 助手技能、偏好 |
| `i18n.go` `frontend/en.js` | Go 与页面的英文词典、语言选择 |
| `frontend/` | 静态页面，无需构建 |
| `tools/genicon` | 生成图标 |
