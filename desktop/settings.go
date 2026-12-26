package main

import (
	"encoding/json"
	"os"
	"path/filepath"
)

// Settings 是桌面版自己的偏好，保存在 agent-cli-x 目录下的 desktop.json。
type Settings struct {
	// 机器页默认显示卡片，DeviceMap 优先于 DeviceList。
	DeviceMap  bool `json:"deviceMap,omitempty"`
	DeviceList bool `json:"deviceList,omitempty"`
	SkipSetup  bool `json:"skipSetup,omitempty"`
	// Notify 控制机器掉线、恢复和任务结束的系统通知。
	Notify bool `json:"notify"`
	// Theme：system / light / dark
	Theme string `json:"theme"`
	// Language：system / zh / en
	Language string `json:"language"`
	// TrayHint 记录是否已提示过“关闭窗口后仍在托盘”。
	TrayHint bool `json:"trayHint"`
}

func homeDir() string {
	if p := os.Getenv("AGENT_CLI_X_HOME"); p != "" {
		return p
	}
	home, err := os.UserHomeDir()
	if err != nil {
		home = "."
	}
	return filepath.Join(home, ".agent-cli-x")
}

func settingsPath() string { return filepath.Join(homeDir(), "desktop.json") }

func loadSettings() Settings {
	s := Settings{Notify: true, Theme: "system", Language: "system"}
	if b, err := os.ReadFile(settingsPath()); err == nil {
		_ = json.Unmarshal(b, &s)
	}
	switch s.Theme {
	case "light", "dark":
	default:
		s.Theme = "system"
	}
	switch s.Language {
	case "zh", "en":
	default:
		s.Language = "system"
	}
	return s
}

func saveSettings(s Settings) error {
	b, err := json.MarshalIndent(s, "", "  ")
	if err != nil {
		return err
	}
	if err := os.MkdirAll(homeDir(), 0o755); err != nil {
		return err
	}
	return os.WriteFile(settingsPath(), b, 0o600)
}
