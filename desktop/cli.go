package main

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"os"
	"os/exec"
	"regexp"
	"strings"
	"sync"
	"time"
)

const (
	cliName = "agent-cli-x.exe"
	// cliEnv 只用于开发和测试：指定要调用的 CLI，此时不安装、不改 PATH。
	cliEnv      = "AGENT_CLI_X_BIN"
	callTimeout = 45 * time.Second
	// slowTimeout 用于升级、重启这类要等对端恢复的操作。
	slowTimeout = 6 * time.Minute
)

// CLI 以子进程调用 agent-cli-x。所有业务都在 CLI 里，桌面版不重新实现协议。
type CLI struct {
	mu   sync.RWMutex
	path string
	// peers 保护 peers.toml：查询对端会顺带刷新缓存，可以并行；登记、修改、删除时独占，
	// 避免被同时进行的查询用旧内容覆盖。
	peers sync.RWMutex
}

func (c *CLI) Path() string {
	c.mu.RLock()
	defer c.mu.RUnlock()
	return c.path
}

func (c *CLI) setPath(p string) {
	c.mu.Lock()
	c.path = p
	c.mu.Unlock()
}

// CLIError 是 CLI 报告的错误，Code 与 src/error.rs 一致。
type CLIError struct {
	Code   string
	Detail string
}

func (e *CLIError) Error() string {
	if hint := errorHints[e.Code]; hint != "" {
		return T(hint) + "\n" + e.Detail
	}
	return e.Detail
}

// 只翻译用户能据此行动的错误；原文作为详情保留，便于搜索和反馈。
var errorHints = map[string]string{
	"connect":             "连不上这台机器：可能已关机、serve 未运行，或防火墙拦截",
	"auth":                "令牌无效或已过期，请让对方重新邀请",
	"policy_denied":       "对方的权限规则不允许这个操作",
	"timeout":             "等待超时，操作可能仍在进行",
	"conflict":            "操作冲突",
	"fingerprint":         "证书指纹不一致，请不要继续，先和对方核对",
	"config":              "本机配置有问题",
	"busy":                "对方正忙，请稍后再试",
	"unsupported":         "对方的 agent-cli-x 版本太旧，请先升级",
	"elevation_required":  "需要管理员权限，请在弹出的窗口中选择“是”",
	"desktop_unavailable": "对方的桌面当前不可用",
}

var errorLine = regexp.MustCompile(`(?s)error\[(\w+)\]: (.*)`)

// parseError 从 stderr 取出 CLI 的错误；没有标准格式时返回最后一段文字。
func parseError(stderr string, runErr error) error {
	stderr = strings.TrimSpace(strings.ReplaceAll(stderr, "\r\n", "\n"))
	if m := errorLine.FindStringSubmatch(stderr); m != nil {
		return &CLIError{Code: m[1], Detail: strings.TrimSpace(m[2])}
	}
	if stderr != "" {
		return &CLIError{Detail: stderr}
	}
	return runErr
}

func (c *CLI) command(ctx context.Context, args ...string) (*exec.Cmd, error) {
	path := c.Path()
	if path == "" {
		return nil, errf("本机还没有安装 agent-cli-x")
	}
	cmd := exec.CommandContext(ctx, path, args...)
	cmd.Env = append(os.Environ(), "AGENT_CLI_X_NO_UPDATE_CHECK=1")
	hideConsole(cmd)
	return cmd, nil
}

// run 执行一条命令，返回 stdout。退出码非 0 视为失败。
func (c *CLI) run(ctx context.Context, timeout time.Duration, stdin string, args ...string) ([]byte, error) {
	ctx, cancel := context.WithTimeout(ctx, timeout)
	defer cancel()
	cmd, err := c.command(ctx, args...)
	if err != nil {
		return nil, err
	}
	var out, errOut bytes.Buffer
	cmd.Stdin, cmd.Stdout, cmd.Stderr = strings.NewReader(stdin), &out, &errOut
	// 命令超时被结束后，常驻的 serve 可能仍持有管道，不无限等待。
	cmd.WaitDelay = 2 * time.Second
	err = cmd.Run()
	if errors.Is(ctx.Err(), context.DeadlineExceeded) {
		return nil, &CLIError{Code: "timeout", Detail: T("agent-cli-x %s 超过 %s 没有完成", args[0], timeout)}
	}
	if err != nil {
		return out.Bytes(), parseError(errOut.String(), err)
	}
	return out.Bytes(), nil
}

// query 执行命令并解析 JSON 输出。
func (c *CLI) query(ctx context.Context, v any, args ...string) error {
	out, err := c.run(ctx, callTimeout, "", append([]string{"--json"}, args...)...)
	if err != nil {
		// doctor 发现问题时以 1 退出，但 stdout 仍是完整报告。
		if e := new(CLIError); !errors.As(err, &e) && json.Unmarshal(out, v) == nil {
			return nil
		}
		return err
	}
	if err := json.Unmarshal(out, v); err != nil {
		return errf("无法解析 agent-cli-x %s 的输出：%w", args[0], err)
	}
	return nil
}
