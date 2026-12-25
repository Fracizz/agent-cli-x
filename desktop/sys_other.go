//go:build !windows

package main

import (
	"errors"
	"os/exec"
)

// 桌面版仅发布 Windows 版，其他平台用于离线测试更新流程和原生界面。
func hideConsole(*exec.Cmd)    {}
func userLanguages() []string  { return nil }
func addUserPath(string) error { return errors.New("PATH installation requires Windows") }
