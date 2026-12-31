package main

import (
	"context"
	"encoding/json"
	"errors"
	"log"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"time"

	"github.com/egoist/mygo"
)

// hubLocal 是 Hub 在本机运行时，本机自己使用的地址：不受本机 IP 变化影响。
const hubLocal = "127.0.0.1:47822"

// HubNode 是 Hub 上登记的一台机器，只有运行 Hub 的机器能看到完整列表。
type HubNode struct {
	Name  string   `json:"name"`
	Addrs []string `json:"addrs"`
	// Seen 是最近一次上报的 Unix 秒。
	Seen int64 `json:"seen"`
}

type HubState struct {
	// Joined 表示本机加入了一个 Hub；Error 非空表示现在连不上它。
	Joined       bool     `json:"joined"`
	Addr         string   `json:"addr"`
	Registered   bool     `json:"registered"`
	Addrs        []string `json:"addrs"`
	SeenSecs     int64    `json:"seenSecs"`
	RelayEnabled bool     `json:"relayEnabled"`
	RelayOnline  bool     `json:"relayOnline"`
	Error        string   `json:"error,omitempty"`
	// Hosting 表示 Hub 由本机运行。
	Hosting bool      `json:"hosting"`
	Nodes   []HubNode `json:"nodes"`
}

// HubJoin 是 `agent-cli-x hub join …` 命令的内容。
type HubJoin struct {
	Addr        string `json:"addr"`
	Key         string `json:"key"`
	Fingerprint string `json:"fingerprint"`
}

var (
	hubHead = regexp.MustCompile(`hub\s+join\s+(\S+)`)
	hubKey  = regexp.MustCompile(`--key[ =]+(\S+)`)
)

func parseHubJoin(text string) (*HubJoin, bool) {
	text, ok := cleanCommand(text)
	if !ok {
		return nil, false
	}
	head, key, fp := hubHead.FindStringSubmatch(text), hubKey.FindStringSubmatch(text), pairFP.FindStringSubmatch(text)
	if head == nil || key == nil || strings.HasPrefix(head[1], "-") || strings.HasPrefix(key[1], "-") {
		return nil, false
	}
	if strings.HasPrefix(head[1], "wss://") && fp == nil {
		return &HubJoin{Addr: head[1], Key: key[1]}, true
	}
	if fp == nil || strings.HasPrefix(head[1], "wss://") {
		return nil, false
	}
	return &HubJoin{Addr: head[1], Key: key[1], Fingerprint: strings.ToLower(fp[1])}, true
}

func readHubNodes(home string) []HubNode {
	var raw map[string]HubNode
	b, err := os.ReadFile(filepath.Join(home, "hub", "nodes.json"))
	if err != nil || json.Unmarshal(b, &raw) != nil {
		return []HubNode{}
	}
	nodes := make([]HubNode, 0, len(raw))
	for _, n := range raw {
		nodes = append(nodes, n)
	}
	slices.SortFunc(nodes, func(a, b HubNode) int { return strings.Compare(a.Name, b.Name) })
	return nodes
}

func (d *Desk) hubHosting(ctx context.Context) bool {
	var v struct {
		Autostart string `json:"autostart"`
	}
	err := d.cli.query(ctx, &v, "autostart", "status", "--hub")
	return err == nil && (v.Autostart == "enabled" || v.Autostart == "misconfigured")
}

func (d *Desk) Hub(ctx context.Context) HubState {
	s := HubState{Addrs: []string{}, Nodes: []HubNode{}, Hosting: d.hubHosting(ctx)}
	if s.Hosting {
		s.Nodes = readHubNodes(homeDir())
	}
	if _, err := os.Stat(filepath.Join(homeDir(), "hub.toml")); err != nil {
		return s
	}
	s.Joined = true
	var v struct {
		Hub          string   `json:"hub"`
		Registered   bool     `json:"registered"`
		Addrs        []string `json:"addrs"`
		SeenSecs     int64    `json:"seen_secs"`
		RelayEnabled bool     `json:"relay_enabled"`
		RelayOnline  bool     `json:"relay_online"`
	}
	if err := d.cli.query(ctx, &v, "hub", "status"); err != nil {
		s.Error = err.Error()
		return s
	}
	s.RelayEnabled, s.RelayOnline = v.RelayEnabled, v.RelayOnline
	s.Addr, s.Registered, s.SeenSecs = v.Hub, v.Registered, v.SeenSecs
	if v.Addrs != nil {
		s.Addrs = v.Addrs
	}
	return s
}

func (d *Desk) ParseHub(text string) *HubJoin {
	j, _ := parseHubJoin(text)
	return j
}

// ClipboardHub 只在剪贴板里恰好有加入命令时返回它。
func (d *Desk) ClipboardHub() *HubJoin { return d.ParseHub(mygo.Clipboard.ReadText()) }

func (d *Desk) JoinHub(ctx context.Context, j HubJoin) error {
	if err := errors.Join(checkArg("Hub 地址", j.Addr), checkArg("接入密钥", j.Key)); err != nil {
		return err
	}
	args := []string{"--json", "hub", "join", j.Addr, "--key", "-"}
	if j.Fingerprint != "" || !strings.HasPrefix(j.Addr, "wss://") {
		if err := checkArg("指纹", j.Fingerprint); err != nil {
			return err
		}
		args = append(args, "--fingerprint", j.Fingerprint)
	}
	_, err := d.cli.run(ctx, callTimeout, j.Key, args...)
	return err
}

func (d *Desk) SetHubRelay(ctx context.Context, enabled bool) error {
	mode := "off"
	if enabled {
		mode = "on"
	}
	_, err := d.cli.run(ctx, callTimeout, "", "--json", "hub", "relay", mode)
	return err
}

func (d *Desk) LeaveHub(ctx context.Context) error {
	_, err := d.cli.run(ctx, callTimeout, "", "hub", "leave")
	return err
}

type HubInvitation struct {
	Join     string   `json:"join"`
	OtherIPs []string `json:"other_ips"`
}

// InviteHub 返回其他机器加入的命令。
func (d *Desk) InviteHub(ctx context.Context) (HubInvitation, error) {
	v := HubInvitation{}
	err := d.cli.query(ctx, &v, "hub", "invite")
	if v.OtherIPs == nil {
		v.OtherIPs = []string{}
	}
	return v, err
}

// HostHub 在本机运行 Hub（开机自启并立即启动，一次 UAC），然后让本机也加入它。
func (d *Desk) HostHub(ctx context.Context) error {
	d.change.Lock()
	defer d.change.Unlock()
	if _, err := os.Stat(filepath.Join(homeDir(), "hub.toml")); err == nil {
		return errf("本机已加入另一个 Hub，请先离开")
	}
	log.Print("开始在本机运行 Hub")
	if _, err := d.cli.run(ctx, slowTimeout, "", "--json", "autostart", "enable", "--hub", "--firewall", "--uac"); err != nil {
		return err
	}
	inv, err := d.InviteHub(ctx)
	if err != nil {
		return err
	}
	j, ok := parseHubJoin(inv.Join)
	if !ok {
		return errf("Hub 已启动，但没有取得加入命令")
	}
	j.Addr = hubLocal
	// 计划任务启动需要一点时间
	for deadline := time.Now().Add(15 * time.Second); ; time.Sleep(500 * time.Millisecond) {
		if err = d.JoinHub(ctx, *j); err == nil {
			return nil
		}
		if e := new(CLIError); ctx.Err() != nil || time.Now().After(deadline) || !errors.As(err, &e) || e.Code != "connect" {
			return errf("Hub 已设置，但本机没能连上它\n%w", err)
		}
	}
}

// UnhostHub 停止在本机运行 Hub；登记记录保留，重新开启后仍可用。
func (d *Desk) UnhostHub(ctx context.Context) error {
	d.change.Lock()
	defer d.change.Unlock()
	if _, err := d.cli.run(ctx, slowTimeout, "", "--json", "autostart", "disable", "--hub", "--uac"); err != nil {
		return err
	}
	log.Print("已停止在本机运行 Hub")
	if b, err := os.ReadFile(filepath.Join(homeDir(), "hub.toml")); err == nil && strings.Contains(string(b), `"`+hubLocal+`"`) {
		return d.LeaveHub(ctx)
	}
	return nil
}
