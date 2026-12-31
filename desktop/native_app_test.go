package main

import (
	"github.com/egoist/mygo/ui"
	"image/png"
	"os"
	"path/filepath"
	"testing"
)

func TestNativeAbout(t *testing.T) {
	old := useEnglish.Load()
	defer useEnglish.Store(old)
	for _, en := range []bool{false, true} {
		useEnglish.Store(en)
		s := &nativeApp{ctx: t.Context(), ready: true, page: "settings", d: &Desk{}, boot: "unsupported"}
		s.overview = Overview{Initialized: true, AppVersion: appVersion(), CLIVersion: "0.0.29", CLIPath: `C:\Users\local\agent-cli-x.exe`}
		docs := "/blob/master/docs/reference.zh-CN.md"
		if en {
			docs = "/blob/master/docs/reference.md"
			s.overview.Settings.Theme = "dark"
		}
		v := ui.NewTester(s.view, 860, 560)
		v.Scroll(600, 350, 0, 1500)
		if !v.HasText(T("关于 Agent CLI X")) || !v.HasText(T("检查更新")) {
			t.Fatal(v.Texts())
		}
		for i, link := range []struct{ label, path string }{
			{T("项目主页"), ""}, {T("使用文档"), docs},
			{T("版本发布"), "/releases"}, {T("反馈问题"), "/issues"},
		} {
			if err := v.Click(link.label); err != nil {
				t.Fatal(err)
			}
			if urls := v.OpenedURLs(); len(urls) != i+1 || urls[i] != repoURL+link.path {
				t.Fatalf("%s opened %v", link.label, urls)
			}
		}
		want := "Agent CLI X\n" + T("桌面版 %s", appVersion()) + "\n" + T("命令行 %s", "0.0.29")
		if err := v.Click(T("复制版本信息")); err != nil || v.Clipboard() != want {
			t.Fatalf("copy: %v, got %q", err, v.Clipboard())
		}
	}
}

func TestNativeDesktop(t *testing.T) {
	t.Setenv("AGENT_CLI_X_HOME", t.TempDir())
	old := useEnglish.Swap(false)
	defer useEnglish.Store(old)
	s := &nativeApp{ctx: t.Context(), ready: true, page: "machines", d: &Desk{}}
	s.overview = Overview{Initialized: true, AppVersion: appVersion(), CLIVersion: appVersion(), Hostname: "home-pc", Settings: Settings{Theme: "light", Language: "zh", Notify: true}}
	s.machines = []Machine{
		{Name: "office", Addr: "10.89.0.2:47821", State: "online", Version: appVersion(), Jobs: 2, OS: "windows", Remark: "Workstation"},
		{Name: "nas", Addr: "10.89.0.3:47821", State: "online", Version: appVersion(), OS: "linux", Remark: "Storage gateway"},
		{Name: "laptop", Addr: "10.89.0.4:47821", State: "offline", OS: "macos", Remark: "Laptop"},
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
	s.page = "settings"
	v.Frame()
	v.Scroll(600, 350, 0, 1500)
	shot("about")
	s.page = "machines"
	s.overview.Settings.Theme = "dark"
	s.overview.Settings.DeviceMap = false
	useEnglish.Store(true)
	v = ui.NewTester(s.view, 860, 560)
	shot("dark")
	if !v.HasText("Machines") {
		t.Fatal("language switch failed")
	}
	s.page = "settings"
	v.Frame()
	v.Scroll(600, 350, 0, 1500)
	shot("about-en")
}
