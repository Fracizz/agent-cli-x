package main

import (
	"bytes"
	"context"
	"crypto/rand"
	"embed"
	"encoding/hex"
	"errors"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"time"
)

// 构建脚本把同版本的 CLI 放进 bundle/，桌面版因此是一个可以直接运行的单文件。
//
//go:embed bundle
var bundle embed.FS

func bundledCLI() []byte {
	b, _ := bundle.ReadFile("bundle/" + cliName)
	return b
}

// compareVersions 比较 x.y.z；带预发布后缀的低于同号正式版。无法识别时 ok 为 false。
func compareVersions(a, b string) (cmp int, ok bool) {
	pa, sa, oka := parseVersion(a)
	pb, sb, okb := parseVersion(b)
	if !oka || !okb {
		return 0, false
	}
	for i := range pa {
		if pa[i] != pb[i] {
			if pa[i] < pb[i] {
				return -1, true
			}
			return 1, true
		}
	}
	switch {
	case sa == sb:
		return 0, true
	case sa == "":
		return 1, true
	case sb == "":
		return -1, true
	}
	return strings.Compare(sa, sb), true
}

func parseVersion(v string) (n [3]int, suffix string, ok bool) {
	v, suffix, _ = strings.Cut(strings.TrimPrefix(strings.TrimSpace(v), "v"), "-")
	parts := strings.Split(v, ".")
	if len(parts) != 3 {
		return n, "", false
	}
	for i, p := range parts {
		x, err := strconv.Atoi(p)
		if err != nil || x < 0 {
			return n, "", false
		}
		n[i] = x
	}
	return n, suffix, true
}

// appendPath 把 dir 追加到 PATH 文本；expand 用于比较带 %VAR% 的条目。
func appendPath(old, dir string, expand func(string) string) (string, bool) {
	norm := func(s string) string {
		return strings.ToLower(strings.TrimRight(filepath.Clean(strings.Trim(s, `" `)), `\/`))
	}
	for _, p := range strings.Split(old, ";") {
		if strings.TrimSpace(p) != "" && norm(expand(p)) == norm(dir) {
			return old, false
		}
	}
	if old = strings.TrimRight(old, "; "); old == "" {
		return dir, true
	}
	return old + ";" + dir, true
}

func randomHex() string {
	b := make([]byte, 4)
	_, _ = rand.Read(b)
	return hex.EncodeToString(b)
}

// replaceFile 用 data 替换 path。运行中的 exe 不能覆盖但可以改名，先挪开旧文件；
// 旧文件命名为 <名称>.old-xxxx.exe，由 serve 或桌面版下次启动时清理。
func replaceFile(path string, data []byte) error {
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		return err
	}
	stem := strings.TrimSuffix(path, filepath.Ext(path))
	tmp := stem + ".new-" + randomHex() + ".exe"
	if err := os.WriteFile(tmp, data, 0o755); err != nil {
		return err
	}
	defer os.Remove(tmp)
	old := stem + ".old-" + randomHex() + ".exe"
	moved := false
	if _, err := os.Stat(path); err == nil {
		if err := os.Rename(path, old); err != nil {
			return errf("无法替换 %s：%w", path, err)
		}
		moved = true
	}
	if err := os.Rename(tmp, path); err != nil {
		if moved {
			_ = os.Rename(old, path)
		}
		return errf("无法写入 %s：%w", path, err)
	}
	if moved {
		_ = os.Remove(old) // 仍在运行时删不掉，留待清理
	}
	return nil
}

// removeOld 清理 replaceFile 留下的旧文件。
func removeOld(path string) {
	stem := strings.TrimSuffix(path, filepath.Ext(path))
	olds, _ := filepath.Glob(stem + ".old-*.exe")
	for _, p := range olds {
		_ = os.Remove(p)
	}
}

func defaultCLIPath() (string, error) {
	home, err := os.UserHomeDir()
	if err != nil {
		return "", errf("无法确定用户目录")
	}
	return filepath.Join(home, ".local", "bin", cliName), nil
}

// findCLI 按“指定的 → PATH → ~/.local/bin”查找已安装的 CLI。
func findCLI() string {
	if p := os.Getenv(cliEnv); p != "" {
		return p
	}
	if p, err := exec.LookPath(cliName); err == nil {
		if abs, err := filepath.Abs(p); err == nil {
			return abs
		}
	}
	if p, err := defaultCLIPath(); err == nil {
		if info, err := os.Stat(p); err == nil && !info.IsDir() {
			return p
		}
	}
	return ""
}

func (c *CLI) version(ctx context.Context) string {
	out, err := c.run(ctx, 15*time.Second, "", "--version")
	if err != nil {
		return ""
	}
	return strings.TrimPrefix(strings.TrimSpace(string(out)), "agent-cli-x ")
}

// ensureInstalled 在本机没有 CLI 时静默放好内嵌的一份。已有 CLI 时不动它：
// 替换需要重启 serve，会打断别人正在执行的命令，由用户点“更新”触发。
func (c *CLI) ensureInstalled() error {
	if p := findCLI(); p != "" {
		c.setPath(p)
		return nil
	}
	data := bundledCLI()
	if len(data) == 0 {
		return errf("本机没有 agent-cli-x，且当前是未内嵌 CLI 的开发构建")
	}
	path, err := defaultCLIPath()
	if err != nil {
		return err
	}
	if err := replaceFile(path, data); err != nil {
		return err
	}
	c.setPath(path)
	if err := addUserPath(filepath.Dir(path)); err != nil {
		return errf("agent-cli-x 已安装，但无法加入 PATH：%w", err)
	}
	return nil
}

// updateCLI 把已安装的 CLI 换成内嵌版本；serve 正在运行时重启它。
func (c *CLI) updateCLI(ctx context.Context) error {
	data := bundledCLI()
	if len(data) == 0 {
		return errf("当前是未内嵌 CLI 的开发构建")
	}
	path := c.Path()
	if path == "" {
		return c.ensureInstalled()
	}
	if cur, err := os.ReadFile(path); err != nil || !bytes.Equal(cur, data) {
		if err := replaceFile(path, data); err != nil {
			return err
		}
	}
	// pid 为 null 表示 serve 本来就没在运行，不擅自启动。还没初始化时 stop 会报配置错误，同样不用管。
	var stopped struct {
		PID *int `json:"pid"`
	}
	if err := c.query(ctx, &stopped, "stop"); err != nil {
		if e := new(CLIError); errors.As(err, &e) && e.Code == "config" {
			return nil
		}
		return errf("已更新，但旧的 serve 没有停下，重启电脑后生效：%w", err)
	}
	if stopped.PID == nil {
		return nil
	}
	_, err := c.run(ctx, callTimeout, "", "--json", "serve")
	return err
}
