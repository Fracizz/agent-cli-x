package main

import (
	"bufio"
	"encoding/json"
	"io"
	"os"
	"path/filepath"
	"slices"
	"strings"
)

const (
	auditTail  = 2 << 20 // 每天的日志最多读末尾 2MB
	auditLimit = 400
)

// Activity 是一条别人对本机的操作。
type Activity struct {
	TS     string `json:"ts"`
	IP     string `json:"ip"`
	Caller string `json:"caller"`
	Op     string `json:"op"`
	OK     bool   `json:"ok"`
	// Text 是这次操作的对象：命令、路径或任务 ID。
	Text string `json:"text"`
	Note string `json:"note,omitempty"`
	OpID string `json:"opId,omitempty"`
	// Undo 表示可以撤销；Undone 表示已经撤销过。
	Undo   bool `json:"undo,omitempty"`
	Undone bool `json:"undone,omitempty"`
}

// readAudit 读取 dir 下最近的审计日志，新的在前。
func readAudit(dir string, limit int) ([]Activity, error) {
	files, err := filepath.Glob(filepath.Join(dir, "*.jsonl"))
	if err != nil {
		return nil, err
	}
	slices.Sort(files)
	slices.Reverse(files)
	list := []Activity{}
	undone := map[string]bool{}
	for _, f := range files {
		day, err := readAuditFile(f)
		if err != nil {
			return nil, err
		}
		slices.Reverse(day)
		for _, a := range day {
			// 倒序读取，撤销记录一定先于原操作出现。
			if (a.Op == "rollback" || a.Op == "purge") && a.OK && a.OpID != "" {
				undone[a.OpID] = true
			}
			switch a.Op {
			case "write", "edit", "put", "rm", "sync":
				a.Undone = undone[a.OpID]
				a.Undo = a.OK && a.OpID != "" && !a.Undone
			}
			list = append(list, a)
			if len(list) >= limit {
				return list, nil
			}
		}
	}
	return list, nil
}

func readAuditFile(path string) ([]Activity, error) {
	f, err := os.Open(path)
	if err != nil {
		return nil, err
	}
	defer f.Close()
	r := bufio.NewReader(f)
	if info, err := f.Stat(); err == nil && info.Size() > auditTail {
		if _, err := f.Seek(-auditTail, io.SeekEnd); err != nil {
			return nil, err
		}
		r.Reset(f)
		_, _ = r.ReadString('\n') // 丢掉被截断的第一行
	}
	var out []Activity
	for {
		line, err := r.ReadString('\n')
		if a, ok := parseActivity(line); ok {
			out = append(out, a)
		}
		if err == io.EOF {
			return out, nil
		}
		if err != nil {
			return nil, err
		}
	}
}

func parseActivity(line string) (Activity, bool) {
	var raw struct {
		TS     string         `json:"ts"`
		IP     string         `json:"ip"`
		Caller string         `json:"caller"`
		Op     string         `json:"op"`
		OK     bool           `json:"ok"`
		Detail map[string]any `json:"detail"`
	}
	if json.Unmarshal([]byte(line), &raw) != nil || raw.Op == "" {
		return Activity{}, false
	}
	str := func(keys ...string) string {
		for _, k := range keys {
			if s, _ := raw.Detail[k].(string); s != "" {
				return s
			}
		}
		return ""
	}
	return Activity{
		TS: raw.TS, IP: raw.IP, Caller: raw.Caller, Op: raw.Op, OK: raw.OK,
		Text: clip(str("cmd", "path", "dest", "pattern", "host", "id", "op_id", "name", "hostname"), 400),
		Note: clip(str("error"), 300),
		OpID: str("op_id"),
	}, true
}

// clip 按字符截断，日志里的脚本可能有几十 KB。
func clip(s string, n int) string {
	s = strings.TrimSpace(s)
	if r := []rune(s); len(r) > n {
		return string(r[:n]) + "…"
	}
	return s
}
