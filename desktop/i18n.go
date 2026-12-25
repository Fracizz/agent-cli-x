package main

import (
	"fmt"
	"strings"
	"sync/atomic"

	"github.com/egoist/mygo"
)

// 源文本是中文，英文在这里；页面的词典在 frontend/en.js。缺译时显示中文，由测试保证完整。
var english = map[string]string{
	"请先完成本机设置":        "Finish setting up this PC first",
	"自启设置未生效，请检查本机诊断": "Startup change was not applied. Check diagnostics.",
	// CLI 错误的说明
	"连不上这台机器：可能已关机、serve 未运行，或防火墙拦截": "Can’t reach this machine. It may be off, not running serve, or blocked by a firewall",
	"令牌无效或已过期，请让对方重新邀请":              "The token is invalid or expired. Ask for a new invitation",
	"对方的权限规则不允许这个操作":                 "Its access rules don’t allow this",
	"等待超时，操作可能仍在进行":                  "Timed out. The operation may still be running",
	"操作冲突": "Conflict",
	"证书指纹不一致，请不要继续，先和对方核对": "The certificate fingerprint doesn’t match. Don’t continue; check with the owner first",
	"本机配置有问题":                    "There is a problem with this PC’s configuration",
	"对方正忙，请稍后再试":                 "It is busy. Try again later",
	"对方的 agent-cli-x 版本太旧，请先升级":  "Its agent-cli-x is too old. Update it first",
	"需要管理员权限，请在弹出的窗口中选择“是”":      "Administrator approval is needed. Choose “Yes” in the prompt",
	"对方的桌面当前不可用":                 "Its desktop isn’t available right now",
	"本机还没有安装 agent-cli-x":        "agent-cli-x isn’t installed on this PC",
	"agent-cli-x %s 超过 %s 没有完成":  "agent-cli-x %s didn’t finish within %s",
	"无法解析 agent-cli-x %s 的输出：%w": "couldn’t read the output of agent-cli-x %s: %w",

	// 参数检查
	"请填写%s":       "Enter the %s",
	"%s包含不支持的字符":  "The %s contains characters that aren’t supported",
	"机器名称":        "machine name",
	"本机名称":        "computer name",
	"目录名称":        "folder name",
	"目录":          "folder",
	"对端目录":        "remote folder",
	"选择上次同步的本机目录": "Choose the local folder used for the last sync",
	"机器登记已变化，请刷新后重新核对": "The machine registration has changed. Refresh and verify it again",
	"不能重新签发默认令牌":       "The default token cannot be reissued here",
	"地址":               "address",
	"令牌":               "token",
	"指纹":               "fingerprint",
	"Hub 地址":           "hub address",
	"接入密钥":             "join key",
	"已经有一台叫 %s 的机器，请换个名称": "There is already a machine named %s. Choose another name",
	"没有这台机器：%s":           "No such machine: %s",
	"没有取得指纹":              "Couldn’t get the fingerprint",
	"有效期只能是长期、4 小时或 8 小时": "Access can be permanent, or last 4 or 8 hours",
	"任务 ID 不正确":           "Invalid job ID",
	"操作 ID 不正确":           "Invalid operation ID",
	"未知位置":                "Unknown location",
	"未知的 AI 助手：%s":        "Unknown AI assistant: %s",

	// 首次设置
	"%s没有完成\n%w": "Couldn’t complete: %s\n%w",
	"开放目录 %s":    "sharing folder %s",
	"开机自启和防火墙设置": "start at boot and firewall",
	"启动服务":       "starting the service",
	"安装技能":       "installing the skill",
	"选择要开放的项目目录": "Choose a project folder to share",

	// 安装与更新
	"正在更新 agent-cli-x": "Updating agent-cli-x",
	"更新窗口未能启动，请重试":     "Couldn’t open the update window. Try again",
	"正在替换程序":           "Replacing application files",
	"正在启动新版":           "Starting the new version",
	"更新完成":             "Update complete",
	"更新未完成":            "Update incomplete",
	"未能确认新版就绪。请查看主窗口提示，或重新打开程序。": "Couldn’t confirm startup. Check the main window or reopen the app.",
	"关闭":               "Close",
	"校验并替换文件":          "Verify and replace files",
	"重新打开 agent-cli-x": "Reopen agent-cli-x",
	"更新正在进行中":          "An update is already in progress",
	"无法替换 %s：%w":       "couldn’t replace %s: %w",
	"无法写入 %s：%w":       "couldn’t write %s: %w",
	"无法确定用户目录":         "Couldn’t find your user folder",
	"本机没有 agent-cli-x，且当前是未内嵌 CLI 的开发构建": "agent-cli-x isn’t installed, and this development build doesn’t include it",
	"agent-cli-x 已安装，但无法加入 PATH：%w":      "agent-cli-x is installed but couldn’t be added to PATH: %w",
	"当前是未内嵌 CLI 的开发构建":                   "This development build doesn’t include agent-cli-x",
	"已更新，但旧的 serve 没有停下，重启电脑后生效：%w":      "Updated, but the old service didn’t stop. Restart the computer to finish: %w",
	"检查更新失败，请确认能访问 GitHub":               "Couldn’t check for updates. Make sure GitHub is reachable",
	"无法识别最新版本号":                          "Couldn’t read the latest version number",
	"下载失败：%w":                            "Download failed: %w",
	"下载失败：服务器返回 %d":                      "Download failed: the server returned %d",
	"下载失败：文件大小异常":                        "Download failed: unexpected file size",
	"下载中断：%w":                            "Download interrupted: %w",
	"版本已变化，请重新检查更新":                      "The version has changed. Check for updates again",
	"校验文件格式不对，已取消更新":                     "The checksum file is malformed. Update canceled",
	"下载的文件校验不通过，已取消更新":                   "The download failed verification. Update canceled",
	"没有权限替换 %s，请把程序移到自己的目录":              "No permission to replace %s. Move the program to a folder of your own",
	"开发构建不能自动更新":                         "Development builds can’t update themselves",

	// Hub
	"本机已加入另一个 Hub，请先离开":    "This PC has joined another hub. Leave it first",
	"Hub 已启动，但没有取得加入命令":    "The hub is running, but its join command couldn’t be read",
	"Hub 已设置，但本机没能连上它\n%w": "The hub is set up, but this PC couldn’t reach it\n%w",

	// 通知
	"%s 掉线了":             "%s went offline",
	"%s 连接不上":            "Can’t connect to %s",
	"%s 恢复在线":            "%s is back online",
	"任务已终止":              "Job stopped",
	"任务进程已消失":            "Job process is gone",
	"任务完成":               "Job finished",
	"任务已结束":              "Job ended",
	"任务失败（退出码 %d）":       "Job failed (exit code %d)",
	"agent-cli-x 仍在后台运行": "agent-cli-x is still running",
	"继续关注机器状态。点托盘图标可重新打开，右键可退出。": "It keeps an eye on your machines. Click the tray icon to open it again, or right-click to quit.",

	// 托盘与右键菜单
	"打开 agent-cli-x": "Open agent-cli-x",
	"邀请别人访问本机…":      "Invite someone to this PC…",
	"退出":             "Quit",
	"撤销":             "Undo",
	"重做":             "Redo",
	"剪切":             "Cut",
	"复制":             "Copy",
	"粘贴":             "Paste",
	"全选":             "Select all",
}

var useEnglish atomic.Bool

// T 返回当前语言的文本，args 按 fmt 格式填入。
func T(zh string, args ...any) string {
	if len(args) == 0 {
		return translate(zh)
	}
	return fmt.Sprintf(translate(zh), args...)
}

// errf 是带翻译的 fmt.Errorf。
func errf(zh string, args ...any) error { return fmt.Errorf(translate(zh), args...) }

func translate(zh string) string {
	if useEnglish.Load() {
		if en, ok := english[zh]; ok {
			return en
		}
	}
	return zh
}

// resolveLanguage 把设置变成实际语言。跟随系统时，用户的首选语言里只要有中文就用中文：
// 不少人的 Windows 显示语言是英文，但同样阅读中文。
func resolveLanguage(setting string, preferred []string) string {
	if setting == "zh" || setting == "en" {
		return setting
	}
	for _, tag := range preferred {
		if strings.HasPrefix(strings.ToLower(tag), "zh") {
			return "zh"
		}
	}
	return "en"
}

// applyLanguage 切换本程序和 MyGo 自带文字（对话框按钮等）的语言。
func applyLanguage(setting string) {
	lang := resolveLanguage(setting, append(userLanguages(), mygo.App.PreferredLanguages()...))
	useEnglish.Store(lang == "en")
	if lang == "zh" {
		lang = "zh-Hans"
	}
	mygo.App.SetLocale(lang)
}
