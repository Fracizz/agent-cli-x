package main

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"maps"
	"slices"
	"sync"
	"time"
)

const (
	probeParallel = 6
	// 窗口可见时勤查，只在托盘时放慢，减少后台进程。
	visibleInterval = time.Minute
	hiddenInterval  = 5 * time.Minute
	// 连续两次连不上才算掉线，避免偶发抖动误报。
	offlineAfter = 2
)

// Machine 是界面上的一台机器：登记信息加最近一次查询结果。
type Machine struct {
	RestrictedWorkspace string `json:"restrictedWorkspace,omitempty"`
	Name                string `json:"name"`
	Addr                string `json:"addr"`
	NodeName            string `json:"nodeName"`
	Hostname            string `json:"hostname,omitempty"`
	OS                  string `json:"os"`
	Arch                string `json:"arch"`
	Shell               string `json:"shell"`
	Remark              string `json:"remark"`
	Fingerprint         string `json:"fingerprint"`
	// State：unknown（还没查过）/ online / offline / error（连得上但被拒绝）
	State     string          `json:"state"`
	Error     string          `json:"error,omitempty"`
	ErrorCode string          `json:"errorCode,omitempty"`
	Version   string          `json:"version"`
	Jobs      int             `json:"jobs"`
	CheckedAt int64           `json:"checkedAt"`
	Info      json.RawMessage `json:"-"`
	// Reverse 为 nil 表示还不知道它能否访问本机；离线后保留上次的结果。
	Reverse *Reverse `json:"-"`

	fails int
}

// Monitor 定期查询所有机器，状态变化时推给界面并发系统通知。
type Monitor struct {
	cli *CLI
	// changed 在单台机器有新结果时调用，notify 发系统通知，均不持锁。
	changed func(Machine)
	notify  func(id, title, body string)
	visible func() bool

	mu       sync.Mutex
	machines map[string]*Machine
	// jobs 记录每台机器上正在运行的任务，用来发现“刚结束”的。
	jobs map[string]map[string]bool
	busy bool
	wake chan struct{}
}

func newMonitor(cli *CLI) *Monitor {
	return &Monitor{cli: cli, machines: map[string]*Machine{}, jobs: map[string]map[string]bool{},
		wake: make(chan struct{}, 1), changed: func(Machine) {}, notify: func(string, string, string) {}, visible: func() bool { return true }}
}

// Wake 让后台循环立刻查一轮，例如窗口重新打开时。
func (m *Monitor) Wake() {
	select {
	case m.wake <- struct{}{}:
	default:
	}
}

func (m *Monitor) Run(ctx context.Context) {
	for {
		_, _ = m.Refresh(ctx)
		wait := hiddenInterval
		if m.visible() {
			wait = visibleInterval
		}
		select {
		case <-ctx.Done():
			return
		case <-m.wake:
		case <-time.After(wait):
		}
	}
}

// List 重新读取登记列表（只读本地文件），保留已有的在线状态。
func (m *Monitor) List(ctx context.Context) ([]Machine, error) {
	if m.cli.Path() == "" {
		return []Machine{}, nil
	}
	var peers []struct {
		Restricted  bool   `json:"restricted"`
		Workspace   string `json:"default_workspace"`
		Name        string `json:"name"`
		Addr        string `json:"addr"`
		NodeName    string `json:"node_name"`
		OS          string `json:"os"`
		Arch        string `json:"arch"`
		Shell       string `json:"shell"`
		Remark      string `json:"remark"`
		Fingerprint string `json:"fingerprint"`
	}
	m.cli.peers.RLock()
	err := m.cli.query(ctx, &peers, "peer", "list")
	m.cli.peers.RUnlock()
	if err != nil {
		return nil, err
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	next := make(map[string]*Machine, len(peers))
	out := make([]Machine, 0, len(peers))
	for _, p := range peers {
		v := m.machines[p.Name]
		// A change of machine or access scope invalidates cached details.
		workspace := ""
		if p.Restricted {
			workspace = p.Workspace
			p.NodeName = ""
		}
		if v == nil || v.Fingerprint != p.Fingerprint || workspace != v.RestrictedWorkspace {
			v = &Machine{State: "unknown"}
			delete(m.jobs, p.Name)
		}
		v.Name, v.Addr, v.NodeName, v.OS, v.Arch = p.Name, p.Addr, p.NodeName, p.OS, p.Arch
		v.Shell, v.Remark, v.Fingerprint = p.Shell, p.Remark, p.Fingerprint
		v.RestrictedWorkspace = workspace
		next[p.Name] = v
		out = append(out, *v)
	}
	m.machines = next
	maps.DeleteFunc(m.jobs, func(name string, _ map[string]bool) bool { return next[name] == nil })
	return out, nil
}

// Refresh 查询所有机器；已有一轮在进行时直接返回当前列表。
func (m *Monitor) Refresh(ctx context.Context) ([]Machine, error) {
	list, err := m.List(ctx)
	if err != nil || len(list) == 0 {
		return list, err
	}
	m.mu.Lock()
	if m.busy {
		m.mu.Unlock()
		return list, nil
	}
	m.busy = true
	m.mu.Unlock()
	defer func() {
		m.mu.Lock()
		m.busy = false
		m.mu.Unlock()
	}()
	var wg sync.WaitGroup
	slots := make(chan struct{}, probeParallel)
	for _, p := range list {
		wg.Go(func() {
			slots <- struct{}{}
			defer func() { <-slots }()
			if ctx.Err() == nil {
				m.Probe(ctx, p.Name)
			}
		})
	}
	wg.Wait()
	return m.Snapshot(), nil
}

// Snapshot 返回当前状态，按名称排序。
func (m *Monitor) Snapshot() []Machine {
	m.mu.Lock()
	defer m.mu.Unlock()
	out := make([]Machine, 0, len(m.machines))
	for _, k := range slices.Sorted(maps.Keys(m.machines)) {
		out = append(out, *m.machines[k])
	}
	return out
}

// Probe 查询一台机器并返回最新状态。
func (m *Monitor) Probe(ctx context.Context, name string) Machine {
	var raw json.RawMessage
	m.cli.peers.RLock()
	err := m.cli.query(ctx, &raw, "info", name)
	m.cli.peers.RUnlock()
	if ctx.Err() != nil {
		return Machine{Name: name, State: "unknown"}
	}
	v, title, body := m.apply(name, raw, err)
	if v.Name == "" {
		return v // 查询期间被移除
	}
	m.changed(v)
	if title != "" {
		m.notify("machine-"+name, title, body)
	}
	if err == nil {
		m.watchJobs(ctx, name, v.Jobs)
	}
	return v
}

// apply 写入查询结果；机器掉线或恢复时返回通知内容。
func (m *Monitor) apply(name string, raw json.RawMessage, err error) (v Machine, title, body string) {
	m.mu.Lock()
	defer m.mu.Unlock()
	p := m.machines[name]
	if p == nil {
		return Machine{}, "", ""
	}
	was := p.State
	p.CheckedAt = time.Now().UnixMilli()
	p.ErrorCode = ""
	if err != nil {
		p.Error, p.fails = err.Error(), p.fails+1
		e := new(CLIError)
		switch {
		case !errors.As(err, &e) || e.Code == "connect" || e.Code == "timeout":
			// 在线的机器第一次连不上时先不变，等下一轮确认
			if was == "online" && p.fails < offlineAfter {
				p.Error = ""
				break
			}
			p.State = "offline"
			if was == "online" {
				return *p, T("%s 掉线了", name), T("%s 连接不上", p.Addr)
			}
		default:
			p.State = "error"
			p.ErrorCode = e.Code
		}
		return *p, "", ""
	}
	var info struct {
		Restricted bool     `json:"restricted"`
		Workspace  string   `json:"default_workspace"`
		Version    string   `json:"version"`
		OS         string   `json:"os"`
		Arch       string   `json:"arch"`
		NodeName   string   `json:"node_name"`
		Hostname   string   `json:"hostname"`
		Jobs       int      `json:"running_jobs"`
		Reverse    *Reverse `json:"reverse"`
	}
	_ = json.Unmarshal(raw, &info)
	p.State, p.Error, p.fails, p.Info = "online", "", 0, raw
	p.Version, p.Jobs, p.Reverse = info.Version, info.Jobs, info.Reverse
	p.OS, p.Arch, p.NodeName = info.OS, info.Arch, info.NodeName
	p.Hostname = info.Hostname
	p.RestrictedWorkspace = ""
	if info.Restricted {
		p.RestrictedWorkspace = info.Workspace
		p.NodeName, p.Hostname, p.Reverse = "", "", nil
	}
	if was == "offline" {
		return *p, T("%s 恢复在线", name), p.Addr
	}
	return *p, "", ""
}

func (m *Monitor) info(name string) json.RawMessage {
	m.mu.Lock()
	defer m.mu.Unlock()
	if p := m.machines[name]; p != nil {
		return p.Info
	}
	return nil
}

// Job 是一个后台任务。
type Job struct {
	Peer    string `json:"peer"`
	ID      string `json:"id"`
	Cmd     string `json:"cmd"`
	Cwd     string `json:"cwd"`
	Status  string `json:"status"`
	Code    *int   `json:"code"`
	Started string `json:"started"`
	Ended   string `json:"ended"`
	MS      int64  `json:"ms"`
}

func (c *CLI) jobs(ctx context.Context, peer string, limit int) ([]Job, error) {
	var v struct {
		Jobs []Job `json:"jobs"`
	}
	if err := c.query(ctx, &v, "job", "list", peer, "--limit", fmt.Sprint(limit)); err != nil {
		return nil, err
	}
	for i := range v.Jobs {
		v.Jobs[i].Peer = peer
		v.Jobs[i].Cmd = clip(v.Jobs[i].Cmd, 600)
	}
	return v.Jobs, nil
}

// watchJobs 只在机器有运行中的任务、或上一轮有任务时才查询，发现结束的就通知。
func (m *Monitor) watchJobs(ctx context.Context, name string, running int) {
	m.mu.Lock()
	before := m.jobs[name]
	m.mu.Unlock()
	if running == 0 && len(before) == 0 {
		return
	}
	jobs, err := m.cli.jobs(ctx, name, 30)
	if err != nil {
		return
	}
	now := map[string]bool{}
	for _, j := range jobs {
		if j.Status == "running" {
			now[j.ID] = true
		} else if before[j.ID] {
			m.notify("job-"+j.ID, jobResult(j)+" · "+name, clip(j.Cmd, 120))
		}
	}
	m.mu.Lock()
	m.jobs[name] = now
	m.mu.Unlock()
}

func jobResult(j Job) string {
	switch {
	case j.Status == "killed":
		return T("任务已终止")
	case j.Status == "lost":
		return T("任务进程已消失")
	case j.Code != nil && *j.Code == 0:
		return T("任务完成")
	case j.Code != nil:
		return T("任务失败（退出码 %d）", *j.Code)
	}
	return T("任务已结束")
}
