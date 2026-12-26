package main

import (
	"bufio"
	"context"
	"errors"
	"strings"
	"testing"
	"unicode/utf8"

	"github.com/egoist/mygo/ui"
)

func TestHistoryStreamLimits(t *testing.T) {
	const unit = "🍵"
	long := strings.Repeat(unit, 100000)
	r := bufio.NewReaderSize(strings.NewReader("a\r\n"+long+"\n\nend"), 16<<10)
	var output historyLog
	if err := streamJobLines(t.Context(), r, output.add); err != nil {
		t.Fatal(err)
	}
	if len(output.lines) != 4 || output.lines[0] != "a" || output.lines[2] != "" || output.lines[3] != "end" {
		t.Fatal("long physical lines must not be split into fake log entries")
	}
	if !utf8.ValidString(output.lines[1]) || !strings.HasSuffix(output.lines[1], "…") || output.lostBytes != int64(len(long)-historyLineRunes*len(unit)) {
		t.Fatal("UTF-8 truncation or omitted byte count is wrong")
	}
	output = historyLog{}
	for range historyMaxLines + 12 {
		output.add("x", 0)
	}
	if output.lostLines != 12 || output.lostBytes != 24 || len(output.lines) != historyMaxLines {
		t.Fatal("line cap not applied")
	}
	for range historyMaxBytes / 1024 {
		output.add(strings.Repeat("a", 1023), 0)
	}
	if output.size != historyMaxBytes || len(output.lines) != historyMaxBytes/1024 {
		t.Fatal("byte cap not applied")
	}
	ctx, cancel := context.WithCancel(t.Context())
	cancel()
	if err := streamJobLines(ctx, r, output.add); !errors.Is(err, context.Canceled) {
		t.Fatal("leaving the task must cancel the reader")
	}
}

func TestHistoryPanels(t *testing.T) {
	s := &nativeApp{page: "jobs", compact: true}
	j := Job{Peer: "computer", ID: "task-1", Cmd: "echo test", Status: "running"}
	s.history.jobs.Jobs = []Job{j}
	s.history.selected = j
	s.history.loaded = true
	s.history.log.add("<script>plain text</script>", 0)
	tt := ui.NewTester(func(c *ui.Context) {
		ui.Column(c).Fill().Gap(14).Children(func() { s.historyPage(c) })
	}, 600, 560)
	if !tt.HasText("<script>plain text</script>") || !tt.HasText(T("复制命令")) {
		t.Fatal(tt.Texts())
	}
	if err := tt.Click(T("终止")); err != nil {
		t.Fatal(err)
	}
	if s.modal == nil || s.busy {
		t.Fatal("kill must wait for explicit confirmation")
	}
	s.closeDialog()
	s.page = "activity"
	s.history.activity = []Activity{
		{TS: "2026-12-25T11:11:11Z", Op: "write", OK: true, Text: "report.md", OpID: "operation-1", Undo: true, Caller: "acx-guest-1234567812345678"},
		{TS: "2026-12-25T11:11:10Z", Op: "exec", OK: false, Text: "exit 1"},
	}
	tt.Frame()
	if tt.HasText("acx-guest-") || !tt.HasText("report.md") || !tt.HasText("exit 1") {
		t.Fatal(tt.Texts())
	}
	if err := tt.Click(T("撤销")); err != nil {
		t.Fatal(err)
	}
	if s.modal == nil || s.busy {
		t.Fatal("undo must wait for explicit confirmation")
	}
	s.closeDialog()
	s.history.actFilter = 3
	tt.Frame()
	if tt.HasText("report.md") || !tt.HasText("exit 1") {
		t.Fatal("failed filter", tt.Texts())
	}
}

func TestWelcomeFolders(t *testing.T) {
	var list []Folder
	for _, f := range []Folder{{"dev", "D:/dev"}, {"dev", "D:/DEV"}, {"dev", "E:/dev"}, {"dev", "F:/dev"}} {
		list = welcomeFolder(list, f)
	}
	if len(list) != 3 || list[1].Name != "dev-2" || list[2].Name != "dev-3" {
		t.Fatal(list)
	}
}

func TestWelcomeExplicitChoices(t *testing.T) {
	s := &nativeApp{overview: Overview{Hostname: "work lab"}, skills: []Skill{{ID: "codex", Name: "Codex", Present: true, State: "missing"}}}
	s.welcome(nil)
	tt := ui.NewTester(func(c *ui.Context) { ui.Column(c).Fill().Gap(12).Children(func() { s.modal.draw(c) }) }, 500, 630)
	if !tt.HasText(T("跳过，我只连接其他机器")) || !tt.HasText(T("不选则开放你的整个用户目录")) {
		t.Fatal("missing skip option or folder warning", tt.Texts())
	}
	for _, label := range []string{T("开机自动启动，并允许通过防火墙"), "Codex"} {
		if info, ok := tt.AccessByRole(ui.RoleCheckBox, label); !ok || info.Checked {
			t.Fatalf("expected unchecked %q", label)
		}
		if err := tt.Click(label); err != nil {
			t.Fatal(err)
		}
		tt.Frame()
		if info, ok := tt.AccessByRole(ui.RoleCheckBox, label); !ok || !info.Checked {
			t.Fatalf("choice lost after redraw %q", label)
		}
	}
}
