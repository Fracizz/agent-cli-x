package main

import (
	"github.com/egoist/mygo/ui"
	"slices"
	"strings"
	"testing"
)

func TestNativeMachineFilters(t *testing.T) {
	peers := []Machine{
		{Name: "old", State: "offline", OS: "windows", Version: "0.0.26"},
		{Name: "office", State: "online", OS: "linux", Remark: "Archive", Addr: "192.0.2.7:47821", Version: "0.0.28"},
		{Name: "dev", State: "online", OS: "windows", Version: "0.0.30"},
	}
	got := deviceState{}.visible(peers)
	if len(got) != 3 || got[0].Name != "dev" || got[1].Name != "office" || peers[0].Name != "old" {
		t.Fatal("unexpected ranking or reordered backend snapshot")
	}
	if !deviceUpgradeAvailable(peers[1], "0.0.30") || deviceUpgradeAvailable(peers[0], "0.0.30") || deviceUpgradeAvailable(peers[2], "0.0.30") {
		t.Fatal("only online older machines should offer updates")
	}
	got = deviceState{query: "  ARCH  Linux 192.0  ", filter: 1}.visible(peers)
	if len(got) != 1 || got[0].Name != "office" {
		t.Fatal("search should match across fields")
	}
	name, detail := deviceLabels(Machine{Name: "ip6-2001-db8--1", Addr: "[2001:db8::1]:47821", Hostname: "office"})
	if name != "2001:db8::1" || detail != "office" {
		t.Fatal("address aliases should show their original address")
	}
}

func TestNativeMachineMenu(t *testing.T) {
	// All actions below stop before a CLI call, directory selection or a write.
	s := &nativeApp{ctx: t.Context(), d: &Desk{}, ready: true, page: "machines", overview: Overview{Hostname: "home", CLIVersion: "0.0.30"},
		machines:  []Machine{{Name: "office", State: "online", Version: "0.0.29", Jobs: 1, Addr: "192.0.2.1:47821", Remark: strings.Repeat("M", 300)}, {Name: "dormant", State: "offline"}},
		relations: RelationMap{Machines: []Relation{{Machine: "office", Kind: relationOut}}, Incoming: []Visitor{{Token: "visitor", IP: "192.0.2.2"}}},
	}
	tt := ui.NewTester(s.view, 860, 860)
	for _, layout := range []Settings{{}, {DeviceList: true}, {DeviceMap: true}} {
		s.overview.Settings = layout
		tt.Frame()
		for _, label := range []string{"office", "visitor", "dormant"} {
			rect, ok := tt.Find(label)
			if !ok || rect.W <= 0 || rect.X+rect.W > 860 {
				t.Fatalf("missing or clipped label %q: %+v", label, rect)
			}
		}
		if err := tt.RightClick("dormant"); err != nil {
			t.Fatal(err)
		}
		if slices.Contains(tt.Menu(), T("重启服务")) || !slices.Contains(tt.Menu(), T("重新检查")) {
			t.Fatalf("offline menu %q", tt.Menu())
		}
		tt.CloseMenu()
		for _, label := range []string{T("升级到 %s", s.overview.CLIVersion), T("重启服务"), T("检查同步冲突"), T("移除")} {
			if err := tt.RightClick("office"); err != nil {
				t.Fatal(err)
			}
			if err := tt.ChooseMenuItem(label); err != nil {
				t.Fatal(err)
			}
			if s.modal == nil || s.busy {
				t.Fatalf("%s must wait for explicit input", label)
			}
			s.closeDialog()
			tt.Frame()
		}
	}
}

// 行内按钮只执行自己的操作，不会同时打开机器详情。
func TestNativeMachineRowActions(t *testing.T) {
	old := useEnglish.Swap(false)
	defer useEnglish.Store(old)
	for i, width := range []int{860, 1120, 860, 1120} {
		s := &nativeApp{ctx: t.Context(), d: &Desk{}, ready: true, page: "machines", overview: Overview{Hostname: "home", CLIVersion: "0.0.30", Settings: Settings{DeviceList: i > 1}},
			machines: []Machine{{Name: "office", State: "online", Version: "0.0.29", Jobs: 2, Addr: "192.0.2.1:47821"}},
		}
		tt := ui.NewTester(s.view, width, 620)
		if err := tt.Click(T("%s 的更多操作", "office")); err != nil {
			t.Fatal(err)
		}
		if s.modal != nil || !slices.Contains(tt.Menu(), T("查看详情")) {
			t.Fatalf("row menu %q, dialog %v", tt.Menu(), s.modal)
		}
		tt.CloseMenu()
		if err := tt.Click(T("可升级")); err != nil {
			t.Fatal(err)
		}
		if s.modal == nil || s.busy || s.modal.heading != T("%s 有 %d 个任务在运行", "office", 2) {
			t.Fatal("upgrade must ask first while jobs are running")
		}
		s.closeDialog()
		// 没有后台任务时也要确认：前台命令不计入任务数，同样会被中断。
		s.machines[0].Jobs = 0
		tt.Frame()
		if err := tt.Click(T("可升级")); err != nil {
			t.Fatal(err)
		}
		if s.modal == nil || s.busy || s.modal.heading != T("升级 %s？", "office") {
			t.Fatal("upgrade must ask first on an idle machine")
		}
		s.closeDialog()
	}
}

func TestNativeMachineAlias(t *testing.T) {
	m := Machine{Name: "192.0.2.9", State: "online", Addr: "192.0.2.9:47821", Hostname: "studio", Remark: "desk"}
	s := &nativeApp{ctx: t.Context(), d: &Desk{}, ready: true, page: "machines", machines: []Machine{m}}
	for _, list := range []bool{false, true} {
		s.overview.Settings.DeviceList = list
		for _, width := range []int{860, 1120} {
			want := "studio · desk"
			if list && width == 860 {
				want += " · " + m.Addr
			}
			if tt := ui.NewTester(s.view, width, 620); !tt.HasText(want) || !tt.HasText(m.Addr) {
				t.Fatalf("list %v, %d: %q", list, width, tt.Texts())
			}
		}
	}
}

func TestNativeOverviewText(t *testing.T) {
	old := useEnglish.Swap(false)
	defer useEnglish.Store(old)
	s := &nativeApp{overview: Overview{Hostname: "home"}}
	for _, test := range []struct {
		states  []string
		heading string
		detail  string
	}{
		{nil, "还没有机器", "本机 home：仅连接其他机器"},
		{[]string{""}, "正在检查机器…", "本机 home：仅连接其他机器"},
		{[]string{"offline", "error"}, "没有在线的机器", "2 台离线 · 本机 home：仅连接其他机器"},
		{[]string{"online", "offline", ""}, "1 台机器可以使用", "1 台离线 · 本机 home：仅连接其他机器"},
	} {
		s.machines = nil
		for _, state := range test.states {
			s.machines = append(s.machines, Machine{State: state})
		}
		if heading, detail := s.overviewText(); heading != test.heading || detail != test.detail {
			t.Errorf("%v: %q, %q", test.states, heading, detail)
		}
	}
}

func TestNativeDeviceEnglishPlurals(t *testing.T) {
	old := useEnglish.Swap(true)
	defer useEnglish.Store(old)
	for _, test := range []struct{ got, want string }{
		{T("%d 天前", int64(1)), "1 day ago"},
		{T("%d 天前", int64(2)), "2 days ago"},
		{T("%s 有 %d 个任务在运行", "office", 1), "office has 1 job running"},
		{T("%s 有 %d 个任务在运行", "office", 2), "office has 2 jobs running"},
	} {
		if test.got != test.want {
			t.Errorf("want %q, got %q", test.want, test.got)
		}
	}
}
