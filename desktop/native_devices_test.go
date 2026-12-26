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
	tt := ui.NewTester(s.view, 860, 620)
	for _, diagram := range []bool{false, true} {
		s.overview.Settings.DeviceMap = diagram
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
	for _, width := range []int{860, 1120} {
		s := &nativeApp{ctx: t.Context(), d: &Desk{}, ready: true, page: "machines", overview: Overview{Hostname: "home", CLIVersion: "0.0.30"},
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
	}
}

func TestNativeMachineAlias(t *testing.T) {
	m := Machine{Name: "192.0.2.9", State: "online", Addr: "192.0.2.9:47821", Hostname: "studio", Remark: "desk"}
	s := &nativeApp{ctx: t.Context(), d: &Desk{}, ready: true, page: "machines", machines: []Machine{m}}
	for width, want := range map[int]string{860: "studio · desk · " + m.Addr, 1120: "studio · desk"} {
		if tt := ui.NewTester(s.view, width, 620); !tt.HasText(want) || !tt.HasText(m.Addr) {
			t.Fatalf("%d: %q", width, tt.Texts())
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
