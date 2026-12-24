package main

import (
	"os/exec"
	"strings"
	"syscall"
	"unsafe"

	"golang.org/x/sys/windows"
	"golang.org/x/sys/windows/registry"
)

const createNoWindow = 0x08000000

// hideConsole 让控制台程序在隐藏的控制台中运行，不弹黑窗口。
func hideConsole(cmd *exec.Cmd) {
	cmd.SysProcAttr = &syscall.SysProcAttr{HideWindow: true, CreationFlags: createNoWindow}
}

// userLanguages 返回用户在 Windows 设置里添加的语言，按优先级排列。
func userLanguages() []string {
	k, err := registry.OpenKey(registry.CURRENT_USER, `Control Panel\International\User Profile`, registry.QUERY_VALUE)
	if err != nil {
		return nil
	}
	defer k.Close()
	langs, _, _ := k.GetStringsValue("Languages")
	return langs
}

// addUserPath 把 dir 加入当前用户的 PATH，已在用户或系统 PATH 中时不改动。
func addUserPath(dir string) error {
	k, err := registry.OpenKey(registry.CURRENT_USER, "Environment", registry.QUERY_VALUE|registry.SET_VALUE)
	if err != nil {
		return err
	}
	defer k.Close()
	old, typ, err := k.GetStringValue("Path")
	if err != nil && err != registry.ErrNotExist {
		return err
	}
	next, changed := appendPath(old, dir, expandEnv)
	if !changed {
		return nil
	}
	// 保持原来的值类型；含 %VAR% 时必须是 REG_EXPAND_SZ，否则变量不会展开。
	if typ == registry.SZ && !strings.Contains(next, "%") {
		err = k.SetStringValue("Path", next)
	} else {
		err = k.SetExpandStringValue("Path", next)
	}
	if err != nil {
		return err
	}
	broadcastEnvironment()
	return nil
}

func expandEnv(s string) string {
	if v, err := registry.ExpandString(s); err == nil {
		return v
	}
	return s
}

// broadcastEnvironment 通知资源管理器重新读取环境变量，新开的终端即可使用。
func broadcastEnvironment() {
	const hwndBroadcast, wmSettingChange, smtoAbortIfHung = 0xffff, 0x001A, 0x0002
	name, _ := windows.UTF16PtrFromString("Environment")
	syscall.NewLazyDLL("user32.dll").NewProc("SendMessageTimeoutW").Call(
		hwndBroadcast, wmSettingChange, 0, uintptr(unsafe.Pointer(name)), smtoAbortIfHung, 2000, 0)
}
