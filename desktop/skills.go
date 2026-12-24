package main

import (
	"bytes"
	"context"
	"os"
	"path/filepath"
	"time"
)

// Skill 是一个 AI 助手的技能安装状态。
type Skill struct {
	ID   string `json:"id"`
	Name string `json:"name"`
	// Present 表示本机用过这个助手（存在它的配置目录）。
	Present bool `json:"present"`
	// State：missing / current / different
	State string `json:"state"`
	Path  string `json:"path"`
}

var assistants = []struct{ id, name, dir string }{
	{"claude", "Claude Code", ".claude"},
	{"codex", "Codex", ".codex"},
	{"cursor", "Cursor", ".cursor"},
}

func skillPath(home, dir string) string {
	return filepath.Join(home, dir, "skills", "agent-cli-x", "SKILL.md")
}

func normalizeText(b []byte) []byte {
	return bytes.TrimSpace(bytes.ReplaceAll(b, []byte("\r\n"), []byte("\n")))
}

func listSkills(home string, want []byte) []Skill {
	out := make([]Skill, 0, len(assistants))
	for _, a := range assistants {
		s := Skill{ID: a.id, Name: a.name, State: "missing", Path: skillPath(home, a.dir)}
		if info, err := os.Stat(filepath.Join(home, a.dir)); err == nil {
			s.Present = info.IsDir()
		}
		if got, err := os.ReadFile(s.Path); err == nil {
			s.State = "different"
			if bytes.Equal(normalizeText(got), normalizeText(want)) {
				s.State = "current"
			}
		}
		out = append(out, s)
	}
	return out
}

func installSkill(home, id string, text []byte) error {
	for _, a := range assistants {
		if a.id != id {
			continue
		}
		path := skillPath(home, a.dir)
		if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
			return err
		}
		return os.WriteFile(path, text, 0o644)
	}
	return errf("未知的 AI 助手：%s", id)
}

func (c *CLI) skillText(ctx context.Context) ([]byte, error) {
	return c.run(ctx, 15*time.Second, "", "skill")
}
