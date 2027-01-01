package main

import (
	"encoding/json"
	"strings"
	"testing"
	"time"

	"github.com/egoist/mygo/ui"
)

func TestPairingDuplicateAddresses(t *testing.T) {
	base := "agent-cli-x peer add demo 172.18.0.1:47821 --token example --fingerprint sha256:" + strings.Repeat("a", 64)
	p, ok := parsePairing(base + " --fallback 172.18.0.1")
	if !ok || p.command() != base || strings.Contains(strings.Join(p.addArgs(), " "), "--fallback") {
		t.Fatal("same address advertised twice")
	}
	p, ok = parsePairing(base + " --fallback 192.168.10.93,172.18.0.1,192.168.10.93")
	if !ok || p.Fallback != "192.168.10.93" {
		t.Fatal("expected a single distinct alternative")
	}
}

func TestPairingMissingAddress(t *testing.T) {
	p := &Pairing{Name: "demo", Addr: "peer-ip.invalid:47821", Token: "example", Fingerprint: "sha256:" + strings.Repeat("a", 64)}
	if pairDefaultName(*p) != p.Name {
		t.Fatal("placeholder used as machine name")
	}
	s := &nativeApp{ctx: t.Context(), d: &Desk{}, ready: true, page: "access", overview: Overview{Initialized: true}}
	s.addDialog(p, "")
	tt := ui.NewTester(s.view, 1024, 800)
	if !tt.HasText(T("请把邀请中的占位地址换成对方可访问的 IP，或选择仅通过 Hub 连接。")) || tt.HasText(p.Token) {
		t.Fatal("missing address must explain recovery without showing the token")
	}
}

func TestPairingFallback(t *testing.T) {
	cmd := "agent-cli-x peer add test 192.168.50.20:49000 --token example --fingerprint sha256:" + strings.Repeat("a", 64) + " --fallback 192.168.60.30,172.16.5.40"
	p, ok := parsePairing(cmd)
	if !ok || p.command() != cmd || p.Fallback != "192.168.60.30,172.16.5.40" {
		t.Fatal("clipboard lost candidate addresses")
	}
	args := strings.Join(p.addArgs(), " ")
	if !strings.Contains(args, "--fallback="+p.Fallback) || strings.Contains(args, p.Token) {
		t.Fatal("CLI must receive backup addresses and read token from stdin")
	}
	for _, extra := range []string{",127.0.0.1,127.0.0.2", ":8080", ",invalid"} {
		if _, ok := parsePairing(cmd + extra); ok {
			t.Fatal("invalid fallback list")
		}
	}
	if strings.Contains(p.singleAddress("192.168.60.30:49000"), "--fallback") {
		t.Fatal("manual address must work with legacy clients")
	}
	s := &nativeApp{ctx: t.Context(), d: &Desk{}, ready: true, page: "access", overview: Overview{Initialized: true}}
	s.addDialog(p, "")
	tt := ui.NewTester(s.view, 1024, 800)
	if !tt.HasText(T("连接失败时依次尝试 %s", "192.168.60.30、172.16.5.40")) || tt.HasText(p.Token) {
		t.Fatal("prefilled invitation must preview addresses and mask the token")
	}
	p.Addr = "hub://"
	if strings.Contains(p.command(), "--fallback") || strings.Contains(strings.Join(p.addArgs(), " "), "--fallback") {
		t.Fatal("relay-only pairing must not try direct addresses")
	}
}

func TestNativePairTarget(t *testing.T) {
	list := []Machine{{Name: "a", Fingerprint: "sha256:abc"}, {Name: "b", Fingerprint: "sha256:abc"}}
	p := Pairing{Name: "other", Fingerprint: "SHA256:ABC"}
	if pairTarget(list, p) != nil || pairTarget(list[:1], p) != &list[0] {
		t.Fatal("ambiguous peer must not be selected")
	}
	p.Name = "b"
	if pairTarget(list, p) != &list[1] {
		t.Fatal("exact alias missing")
	}
	p.Fingerprint = "sha256:def"
	if pairTarget(list, p) != nil {
		t.Fatal("a name alone does not identify a peer")
	}
	for addr, alias := range map[string]string{"hub://": "b", "[fe80::2%5]:47821": "ip6-fe80--2-5", "192.0.2.16:47821": "192.0.2.16"} {
		p.Addr = addr
		if got := pairDefaultName(p); got != alias {
			t.Fatalf("alias %q for %q", got, addr)
		}
	}
	now := time.Unix(1000000, 0)
	token := tokenInfo{Expires: now.Add(time.Hour + time.Second).Format(time.RFC3339)}
	if pairRemaining(token, now) != T("剩余 %d 小时 %d 分钟", 1, 1) || pairRemaining(token, now.Add(2*time.Hour)) != T("已过期") {
		t.Fatal("incorrect remaining time")
	}
}

func TestNativePairingAndAccess(t *testing.T) {
	oldFP := "sha256:" + strings.Repeat("1", 64)
	newFP := "sha256:" + strings.Repeat("2", 64)
	s := &nativeApp{ctx: t.Context(), d: &Desk{}, ready: true, page: "access", overview: Overview{Initialized: true, Self: map[string]any{"workspaces": map[string]any{"work": "/example"}}}, machines: []Machine{{Name: "demo", Fingerprint: oldFP}}}
	s.pair.tokens = []tokenInfo{{Name: defaultToken}, {Name: "guest", NoRelay: true, Restricted: &restrictedProfile{Workspace: "work", Preset: "developer", Upload: true}, Expires: "2025-01-01T00:00:00Z", Expired: true}}
	tt := ui.NewTester(s.view, 1024, 800)
	for _, want := range []string{"guest", T("已过期"), T("不可借道"), T("受限工作区 %s", "work"), "/example"} {
		if !tt.HasText(want) {
			t.Fatalf("access view missing %q", want)
		}
	}
	if err := tt.Click(T("停止开放")); err != nil {
		t.Fatal(err)
	}
	if !tt.HasText(T("\n\n这是最后一个目录，移除后会改为开放你的整个用户目录。")) {
		t.Fatal("last workspace warning missing")
	}
	s.closeDialog()
	tt.Frame()
	if err := tt.Click(T("重新邀请")); err != nil {
		t.Fatal(err)
	}
	if _, found := tt.Find(T("长期")); found || !tt.HasText(T("生成新邀请")) || !tt.HasText(T("受限模式")) {
		t.Fatal("temporary renewal must not become permanent")
	}
	if !tt.HasText("developer") || !tt.HasText(T("续签保留签发时的权限，不会重新加载现场配置。")) || tt.HasText(T("受限预设")) {
		t.Fatal("renewal must show the stored policy without editing it")
	}
	s.addDialog(&Pairing{Name: "peer", Addr: "192.0.2.1:47821", Token: "dummy-secret", Fingerprint: newFP}, "demo")
	tt.Frame()
	if !tt.HasText(oldFP) || !tt.HasText(newFP) || tt.HasText("dummy-secret") || !tt.HasText(T("我已和对方核对，指纹一致")) {
		t.Fatal("replacement confirmation or token masking missing")
	}
	s.addDialog(&Pairing{Name: "peer", Addr: "192.0.2.1:47821", Token: "dummy-secret"}, "")
	tt.Frame()
	if tt.HasText(T("连接并添加")) || !tt.HasText(T("读取对方的指纹")) {
		t.Fatal("missing fingerprint cannot submit")
	}
	s.joinHubDialog(&HubJoin{Addr: "192.0.2.1", Key: "hub-secret", Fingerprint: newFP})
	tt.Frame()
	if !tt.HasText(newFP) || tt.HasText("hub-secret") {
		t.Fatal("Hub identity preview must hide key")
	}
}

func TestNativeHealthAndHub(t *testing.T) {
	s := &nativeApp{ctx: t.Context(), d: &Desk{}, ready: true, page: "health", overview: Overview{Initialized: true}}
	s.health = []map[string]any{
		{"check": "local serve", "status": "fail", "detail": "something listens on 127.0.0.1"},
		{"check": "firewall", "status": "warn", "detail": "needs rule"},
		{"check": "workspace", "status": "ok", "detail": "work = /tmp"},
		{"check": "workspace", "status": "ok", "detail": "other = /demo"},
	}
	tt := ui.NewTester(s.view, 920, 720)
	if s.healthSummary() != T("其他机器无法访问") || !tt.HasText(T("有 %d 项需要处理", 2)) || healthAction("local serve", "fail", "something listens") != "" || healthAction("firewall", "skip", "") != "" {
		t.Fatal("incorrect health state or unsupported repair")
	}
	if err := tt.Click(T("一键修复")); err != nil {
		t.Fatal(err)
	}
	if !tt.HasText(T("会为本机服务添加防火墙放行规则。")) || s.busy {
		t.Fatal("repair must wait for confirmation")
	}
	s.closeDialog()
	s.page = "hub"
	s.hub = HubState{Joined: true, Registered: true, SeenSecs: 1600}
	tt.Frame()
	if !tt.HasText(T("本机的地址没有及时上报")) {
		t.Fatal("stale registration")
	}
	if err := tt.Click(T("开启中继")); err != nil {
		t.Fatal(err)
	}
	if s.modal == nil || s.busy {
		t.Fatal("relay must wait for confirmation")
	}
}

func TestNativeVerifySwitch(t *testing.T) {
	var checked bool
	s := &nativeApp{}
	tt := ui.NewTester(func(c *ui.Context) {
		s.toggle(c, "verified", "test", "", checked, false, func(on bool) { checked = on })
	}, 300, 100)
	label, _ := tt.Find("test")
	tt.ClickAt(280, label.Y+label.H/2)
	if !checked {
		t.Fatal("switch did not update")
	}
}

func TestNativeInviteRestrictionChoices(t *testing.T) {
	old := useEnglish.Load()
	defer useEnglish.Store(old)
	for _, english := range []bool{false, true} {
		useEnglish.Store(english)
		s := &nativeApp{}
		opts := inviteOptions{restricted: true}
		tt := ui.NewTester(func(c *ui.Context) {
			ui.Column(c).FillWidth().Children(func() { s.inviteRestrictions(c, &opts) })
		}, 496, 400)
		for _, tc := range []struct{ label, preset string }{
			{T("严格"), "strict"}, {T("开发"), "developer"}, {T("自定义"), "custom"}, {T("默认"), ""},
		} {
			if err := tt.Click(tc.label); err != nil {
				t.Fatal(err)
			}
			tt.Frame()
			custom := tc.preset == "custom"
			if opts.preset != tc.preset || tt.HasText(T("工作区名称")) == custom || tt.HasText(T("配置名称")) != custom {
				t.Fatalf("inconsistent fields for %s: %+v", tc.label, opts)
			}
		}
	}
}

func TestRestrictedSnapshotSummary(t *testing.T) {
	for _, tc := range []struct {
		input, preset, env string
	}{
		{`{"restricted":{"workspace":"app","preset":"developer","read_project_env":true,"upload":false,"download":true}}`, "developer", T("允许")},
		{`{"restricted":{"workspace":"app","preset":"developer","read_project_env":false,"upload":false,"download":true}}`, "developer", T("禁止")},
		{`{"restricted":{"workspace":"app","preset":"strict","upload":false,"download":true}}`, "strict", T("禁止")},
		{`{"restricted":{"workspace":"app","sandbox":true,"upload":false,"download":true}}`, "sandbox", T("禁止")},
	} {
		var result map[string]any
		var token tokenInfo
		if json.Unmarshal([]byte(tc.input), &result) != nil || json.Unmarshal([]byte(tc.input), &token) != nil || token.Restricted == nil {
			t.Fatal("invalid snapshot")
		}
		want := T("受限工作区 %s · 上传%s · 批量下载%s", "app", T("禁止"), T("允许")) + "\n" +
			T("预设 %s · 项目 .env 读取%s（仅 Unix，仍受路径规则限制）", tc.preset, tc.env)
		if restrictedPreview(result) != want || token.Restricted.summary() != want {
			t.Fatalf("preview and renewal must match the issued policy: %s", tc.input)
		}
	}
}

func TestRestrictedPreviewAndDevice(t *testing.T) {
	if restrictedPreview(nil) != "" {
		t.Fatal("unrestricted preview")
	}
	result := map[string]any{"restricted": map[string]any{"workspace": "work", "upload": true, "download": false}}
	if restrictedPreview(result) != T("受限工作区 %s · 上传%s · 批量下载%s", "work", T("允许"), T("禁止")) {
		t.Fatal("unexpected restricted preview")
	}
	monitor := newMonitor(nil)
	monitor.machines["demo"] = &Machine{Name: "demo", NodeName: "old", Hostname: "old"}
	m, _, _ := monitor.apply("demo", []byte(`{"version":"0.0.38","restricted":true,"default_workspace":"work"}`), nil)
	_, label := deviceLabels(m)
	if label != T("受限工作区 %s", "work") || m.Hostname != "" || m.NodeName != "" || deviceUpgradeAvailable(m, "0.0.39") {
		t.Fatal("restricted device should show workspace and no upgrade")
	}
	m, _, _ = monitor.apply("demo", []byte(`{"version":"0.0.38","default_workspace":"work","node_name":"normal"}`), nil)
	if m.RestrictedWorkspace != "" || !deviceUpgradeAvailable(m, "0.0.39") {
		t.Fatal("restriction remained after refresh")
	}
}
