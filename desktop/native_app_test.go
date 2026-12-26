package main

import (
	"github.com/egoist/mygo/ui"
	"image/png"
	"os"
	"path/filepath"
	"testing"
)

func TestNativeDesktop(t *testing.T) {
	t.Setenv("AGENT_CLI_X_HOME", t.TempDir())
	old := useEnglish.Swap(false)
	defer useEnglish.Store(old)
	s := &nativeApp{ctx: t.Context(), ready: true, page: "machines", d: &Desk{}}
	s.overview = Overview{Initialized: true, AppVersion: appVersion(), CLIVersion: appVersion(), Hostname: "home-pc", Settings: Settings{Theme: "light", Language: "zh", Notify: true}}
	s.machines = []Machine{
		{Name: "office", Addr: "10.89.0.2:47821", State: "online", Version: appVersion(), Jobs: 2, OS: "windows", Remark: "公司电脑"},
		{Name: "nas", Addr: "10.89.0.3:47821", State: "online", Version: appVersion(), OS: "linux", Remark: "NAS 网关"},
		{Name: "laptop", Addr: "10.89.0.4:47821", State: "offline", OS: "macos", Remark: "笔记本"},
	}
	s.health = []map[string]any{{"check": "local serve", "status": "ok", "detail": "127.0.0.1:47821"}}
	s.relations = RelationMap{Machines: []Relation{{Machine: "office", Kind: relationBoth}, {Machine: "nas", Kind: relationOut}}, Incoming: []Visitor{{Token: "guest", IP: "10.89.0.5"}}}
	s.skills = []Skill{{ID: "codex", Name: "Codex", Present: true, State: "missing"}}
	v := ui.NewTester(s.view, 1120, 740)
	shot := func(name string) {
		t.Helper()
		if out := os.Getenv("ACX_NATIVE_SHOTS"); out != "" {
			f, err := os.Create(filepath.Join(out, "acx-"+name+".png"))
			if err != nil {
				t.Fatal(err)
			}
			defer f.Close()
			if err := png.Encode(f, v.Image()); err != nil {
				t.Fatal(err)
			}
		}
	}
	click := func(label string) {
		t.Helper()
		if err := v.Click(label); err != nil {
			t.Fatalf("click %s: %v", label, err)
		}
	}
	shot("machines")
	click(T("添加机器"))
	shot("add")
	click(T("关闭"))
	click(T("邀请访问本机"))
	shot("invite")
	click(T("关闭"))
	s.overview.Settings.DeviceMap = true
	v.Frame()
	shot("map")
	s.welcome(nil)
	v.Frame()
	shot("welcome")
	if !v.HasText(T("开始使用")) {
		t.Fatal("setup actions missing")
	}
	click(T("关闭"))
	v.Key(ui.Ctrl, ui.KeyK)
	if s.modal == nil {
		t.Fatal("quick navigation did not open")
	}
	click(T("关闭"))
	for _, p := range navPages() {
		s.page = p.id
		v.Frame()
		if !v.HasText(p.label) {
			t.Errorf("page %s missing", p.id)
		}
	}
	s.page = "machines"
	s.overview.Settings.Theme = "dark"
	s.overview.Settings.DeviceMap = false
	useEnglish.Store(true)
	v = ui.NewTester(s.view, 860, 560)
	shot("dark")
	if !v.HasText("Machines") {
		t.Fatal("language switch failed")
	}
}
