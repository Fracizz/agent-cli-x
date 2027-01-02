package main

import (
	"context"
	"crypto/sha256"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"testing"
)

func TestVersionMatchesCLI(t *testing.T) {
	cargo, err := os.ReadFile("../Cargo.toml")
	if err != nil {
		t.Fatal(err)
	}
	m := regexp.MustCompile(`(?m)^version = "(.+?)"`).FindSubmatch(cargo)
	if m == nil || string(m[1]) != appVersion() {
		t.Fatalf("mygo.json 的版本 %s 与 Cargo.toml 不一致", appVersion())
	}
}

func TestCompareVersions(t *testing.T) {
	for _, c := range []struct {
		a, b string
		want int
		ok   bool
	}{
		{"0.0.28", "0.0.28", 0, true}, {"0.0.9", "0.0.28", -1, true}, {"v1.0.0", "0.9.9", 1, true},
		{"0.0.28-beta.1", "0.0.28", -1, true}, {"0.0.28", "0.0.28-beta.1", 1, true}, {"", "0.0.28", 0, false}, {"1.2", "1.2.3", 0, false},
	} {
		if got, ok := compareVersions(c.a, c.b); got != c.want || ok != c.ok {
			t.Errorf("%s ? %s = %d %v", c.a, c.b, got, ok)
		}
	}
}

func TestAppendPath(t *testing.T) {
	expand := func(s string) string { return strings.ReplaceAll(s, "%USERPROFILE%", `C:\Users\me`) }
	dir := `C:\Users\me\.local\bin`
	for _, old := range []string{dir, `C:\x;%USERPROFILE%\.local\bin\`, `"c:\users\ME\.local\bin";D:\y`} {
		if got, changed := appendPath(old, dir, expand); changed || got != old {
			t.Errorf("重复加入：%s → %s", old, got)
		}
	}
	for old, want := range map[string]string{"": dir, `C:\x`: `C:\x;` + dir, `C:\x;`: `C:\x;` + dir} {
		if got, changed := appendPath(old, dir, expand); !changed || got != want {
			t.Errorf("%q → %q", old, got)
		}
	}
}

func TestReplaceFile(t *testing.T) {
	p := filepath.Join(t.TempDir(), "sub", "app.exe")
	for _, text := range []string{"one", "two"} {
		if err := replaceFile(p, []byte(text)); err != nil {
			t.Fatal(err)
		}
		if b, _ := os.ReadFile(p); string(b) != text {
			t.Fatalf("内容是 %q", b)
		}
	}
	if left, _ := os.ReadDir(filepath.Dir(p)); len(left) != 1 {
		t.Fatalf("留下了临时文件：%v", left)
	}
}

// 打包前 bundle/ 里才有 CLI：确认嵌入的程序能释放、能运行，且版本一致。
func TestBundledCLI(t *testing.T) {
	data := bundledCLI()
	if len(data) == 0 {
		t.Skip("没有嵌入 CLI")
	}
	c := &CLI{path: filepath.Join(t.TempDir(), cliName)}
	if err := replaceFile(c.path, data); err != nil {
		t.Fatal(err)
	}
	if v := c.version(context.Background()); v != appVersion() {
		t.Fatalf("嵌入的 CLI 是 %q，桌面版是 %s", v, appVersion())
	}
}

func TestParsePairing(t *testing.T) {
	fp := "sha256:" + strings.Repeat("ab", 32)
	cmd := "agent-cli-x peer add build-01 10.0.0.5:47821 --token abc123 --fingerprint " + fp
	for _, text := range []string{cmd, "麻烦执行：\n`" + cmd + "`\n谢谢", strings.Replace(cmd, " --token", " \\\r\n  --token", 1), strings.ReplaceAll(cmd, "--", "—")} {
		p, ok := parsePairing(text)
		if !ok || *p != (Pairing{Name: "build-01", Addr: "10.0.0.5:47821", Token: "abc123", Fingerprint: fp}) {
			t.Errorf("%q → %+v", text, p)
		}
	}
	if p, ok := parsePairing("agent-cli-x peer add a 1.2.3.4 --token t"); !ok || p.Fingerprint != "" {
		t.Errorf("没有指纹时应仍能识别：%+v", p)
	}
	for _, text := range []string{"", "hello", "agent-cli-x peer add a 1.2.3.4", "agent-cli-x peer add --token t x"} {
		if p, ok := parsePairing(text); ok {
			t.Errorf("不应识别 %q：%+v", text, p)
		}
	}
}

func TestPairTarget(t *testing.T) {
	list := []Machine{{Name: "build", Fingerprint: "sha256:ab"}}
	for _, tc := range []struct {
		name, previous string
		ok             bool
	}{
		{"new", "", true}, {"build", "", false},
		{"build", "SHA256:AB", true}, {"build", "sha256:cd", false},
		{"removed", "sha256:ab", false},
	} {
		if err := checkPairTarget(list, tc.name, tc.previous); (err == nil) != tc.ok {
			t.Errorf("%+v: %v", tc, err)
		}
	}
}

func TestInviteRestrictionChoices(t *testing.T) {
	for _, tc := range []struct {
		preset, profile, workspace, want string
	}{
		{"", "", "", "--restricted"},
		{"strict", "", "docs", "--preset strict --workspace docs"},
		{"developer", "stale-profile", "", "--preset developer"},
		{"developer", "", "work", "--preset developer --workspace work"},
		{"custom", " review ", "stale-workspace", "--profile review"},
	} {
		opts := inviteOptions{restricted: true, noRelay: true, preset: tc.preset, profile: tc.profile, workspace: tc.workspace}
		args, err := inviteArgs("guest", 4, opts)
		if err != nil || strings.Join(args, " ") != "token add guest --code --ttl 4h "+tc.want+" --no-relay" {
			t.Fatalf("invite %+v: %v %v", tc, args, err)
		}
		opts.renew = true
		args, err = inviteArgs("guest", 4, opts)
		if err != nil || strings.Join(args, " ") != "token rotate guest --ttl 4h" {
			t.Fatalf("renewal must preserve the stored snapshot: %v %v", args, err)
		}
	}
	for _, opts := range []inviteOptions{
		{restricted: true, preset: "custom", profile: " "},
		{restricted: true, preset: "custom", profile: "--workspace"},
		{restricted: true, preset: "custom", profile: "site\nextra"},
		{restricted: true, preset: "sandbox"},
		{restricted: true, preset: "unknown"},
	} {
		if args, err := inviteArgs("guest", 0, opts); err == nil {
			t.Fatalf("unexpected invitation for %+v: %v", opts, args)
		}
	}
}

func TestInviteArgs(t *testing.T) {
	opts := inviteOptions{restricted: true, workspace: "proj"}
	args, err := inviteArgs("guest", 4, opts)
	if err != nil || strings.Join(args, " ") != "token add guest --code --ttl 4h --restricted --workspace proj --allow-relay" {
		t.Fatalf("restricted invitation: %v %v", args, err)
	}
	opts.renew = true
	args, err = inviteArgs("guest", 4, opts)
	if err != nil || strings.Join(args, " ") != "token rotate guest --ttl 4h" {
		t.Fatalf("renewal: %v %v", args, err)
	}
	first, err := inviteArgs("  ", 4, inviteOptions{noRelay: true})
	if err != nil || !regexp.MustCompile(`^token add acx-guest-[0-9a-f]{16} --code --ttl 4h --no-relay$`).MatchString(strings.Join(first, " ")) {
		t.Fatalf("匿名邀请：%v %v", first, err)
	}
	next, err := inviteArgs("", 4, inviteOptions{noRelay: true})
	if err != nil || slices.Equal(first, next) {
		t.Fatal("每次留空都应生成独立邀请")
	}
	for _, tc := range []struct {
		name  string
		hours int
		renew bool
		want  string
	}{
		{"a", 0, false, "token add a --no-relay"},
		{"a", 4, false, "token add a --code --ttl 4h --no-relay"},
		{"a", 0, true, "token rotate a"},
		{"a", 8, true, "token rotate a --ttl 8h"},
		{"a", 2160, false, "token add a --code --ttl 2160h --no-relay"}, {"a", 2161, false, ""},
		{"", 4, true, ""},
		{"default", 0, true, ""}, {"a", 1, true, ""}, {"--help", 4, true, ""},
	} {
		args, err := inviteArgs(tc.name, tc.hours, inviteOptions{noRelay: true, renew: tc.renew})
		if (err != nil) != (tc.want == "") || strings.Join(args, " ") != tc.want {
			t.Errorf("%+v: %v %v", tc, args, err)
		}
	}
}

// 页面和 Go 里每条需要翻译的文字都有英文，占位符一致，词典里也没有多余的条目。
func TestTranslationsComplete(t *testing.T) {
	han := regexp.MustCompile(`\p{Han}`)
	check := func(name string, used, dict map[string]string, holes *regexp.Regexp) {
		if len(used) < 50 {
			t.Fatalf("%s 只找到 %d 条，提取规则可能失效", name, len(used))
		}
		for zh := range used {
			en, ok := dict[zh]
			if !ok {
				t.Errorf("%s 缺少英文：%s", name, zh)
				continue
			}
			for _, one := range strings.Split(en, " | ") {
				if a, b := holes.FindAllString(zh, -1), holes.FindAllString(one, -1); !slices.Equal(slices.Sorted(slices.Values(a)), slices.Sorted(slices.Values(b))) {
					t.Errorf("%s 占位符不一致：%s → %s", name, zh, one)
				}
			}
			if han.MatchString(en) {
				t.Errorf("%s 英文里有中文：%s", name, en)
			}
		}
		for zh := range dict {
			if _, ok := used[zh]; !ok {
				t.Errorf("%s 词典里有用不到的条目：%s", name, zh)
			}
		}
	}
	read := func(p string) string {
		b, err := os.ReadFile(p)
		if err != nil {
			t.Fatal(err)
		}
		return string(b)
	}

	used := map[string]string{}
	files, _ := filepath.Glob("*.go")
	for _, p := range files {
		if strings.HasSuffix(p, "_test.go") || p == "i18n.go" {
			continue
		}
		for _, m := range regexp.MustCompile(`\b(?:T|errf|checkArg)\(("(?:[^"\\]|\\.)*")`).FindAllStringSubmatch(read(p), -1) {
			s, err := strconv.Unquote(m[1])
			if err != nil {
				t.Fatal(err)
			}
			used[s] = p
		}
	}
	for _, s := range errorHints {
		used[s] = "cli.go"
	}
	check("Go", used, english, regexp.MustCompile(`%[a-z]`))
}

func TestResolveLanguage(t *testing.T) {
	for _, c := range []struct {
		setting string
		system  []string
		want    string
	}{
		{"system", []string{"en-US", "zh-Hans"}, "zh"}, {"system", []string{"en-US", "de"}, "en"}, {"system", nil, "en"},
		{"en", []string{"zh-Hans"}, "en"}, {"zh", []string{"en-US"}, "zh"},
	} {
		if got := resolveLanguage(c.setting, c.system); got != c.want {
			t.Errorf("%s %v → %s", c.setting, c.system, got)
		}
	}
}

func TestVisitorIdentity(t *testing.T) {
	pair, ok := parseActivity(`{"ts":"2","caller":"a","ip":"10.0.0.8","op":"pair","ok":true,"detail":{"hostname":"dev-pc"}}`)
	if !ok {
		t.Fatal("无法解析配对记录")
	}
	seen := visits([]Activity{
		{TS: "4", IP: "10.0.0.8", Caller: "a", Op: "exec", OK: true},
		{TS: "3", IP: "10.0.0.8", Caller: "b", Op: "pair", Text: "other-pc", OK: true},
		pair,
		{TS: "1", IP: "10.0.0.8", Caller: "a", Op: "pair", Text: "old-pc", OK: true},
	})
	tokens := []tokenInfo{{Name: "a"}, {Name: "b"}, {Name: "c"}}
	attachVisits(tokens, seen)
	if tokens[0].IP != pair.IP || tokens[0].Hostname != "dev-pc" || tokens[1].Hostname != "other-pc" || tokens[2].IP != "" {
		t.Fatalf("访问者识别有误：%+v", tokens)
	}
	in := buildRelations(nil, tokens, seen).Incoming
	if in[0].Hostname != "dev-pc" || in[0].Last != "4" {
		t.Fatalf("配对后的操作不应丢失电脑名：%+v", in)
	}
	renewed := []tokenInfo{{Name: "a", Created: "5"}}
	attachVisits(renewed, seen)
	if renewed[0].IP != "" || buildRelations(nil, renewed, seen).Incoming[0].IP != "" {
		t.Fatal("重新签发后不能沿用旧邀请的连接信息")
	}
}

func TestRelations(t *testing.T) {
	audit := []Activity{
		{TS: "9", IP: "10.0.0.3", Caller: "guess", OK: true}, {TS: "8", IP: "127.0.0.1", Caller: "default", OK: true},
		{TS: "7", IP: "10.0.0.9", Caller: "default", OK: true}, {TS: "6", IP: "10.0.0.9", Caller: "default", OK: true},
		{TS: "5", IP: "10.0.0.2", Caller: "revoked", OK: true}, {TS: "4", IP: "10.0.0.8", Caller: "laptop", OK: true},
		{TS: "3", IP: "10.0.0.4", Caller: "", OK: false},
	}
	machines := []Machine{
		{Name: "both", Addr: "10.0.0.1:1", Reverse: &Reverse{Access: true, Token: "for-both"}},
		{Name: "stale", Addr: "10.0.0.2:1", Reverse: &Reverse{Registered: true}},
		{Name: "revoked", Addr: "10.0.0.5:1", Reverse: &Reverse{Access: true, Token: "gone"}},
		{Name: "old", Addr: "10.0.0.3:1"}, {Name: "offline", Addr: "10.0.0.4:1"},
	}
	tokens := []tokenInfo{{Name: "default"}, {Name: "for-both"}, {Name: "guess"}, {Name: "laptop"}, {Name: "unused"}, {Name: "gone", Expired: true}}
	got := buildRelations(machines, tokens, visits(audit))
	want := []Relation{
		{Machine: "both", Kind: relationBoth, Token: "for-both"}, {Machine: "stale", Kind: relationOut, Stale: true},
		{Machine: "revoked", Kind: relationOut, Stale: true},
		{Machine: "old", Kind: relationBoth, Token: "guess", Guess: true}, {Machine: "offline", Kind: relationUnknown},
	}
	if !slices.Equal(got.Machines, want) {
		t.Errorf("%+v", got.Machines)
	}
	in := []Visitor{{Token: "default", IP: "10.0.0.9", Last: "7"}, {Token: "laptop", IP: "10.0.0.8", Last: "4"}, {Token: "unused"}}
	if !slices.Equal(got.Incoming, in) {
		t.Errorf("%+v", got.Incoming)
	}
}

func TestParseHubJoin(t *testing.T) {
	fp := "sha256:" + strings.Repeat("cd", 32)
	cmd := "agent-cli-x hub join 10.0.0.2 --key abc123 --fingerprint " + fp
	for _, text := range []string{cmd, "在每台机器执行：\n`" + cmd + "`", strings.ReplaceAll(cmd, "--", "—")} {
		if j, ok := parseHubJoin(text); !ok || *j != (HubJoin{"10.0.0.2", "abc123", fp}) {
			t.Errorf("%q → %+v", text, j)
		}
	}
	for _, text := range []string{"", "agent-cli-x hub join 10.0.0.2 --key abc", "agent-cli-x peer add a 1.2.3.4 --token t --fingerprint " + fp} {
		if j, ok := parseHubJoin(text); ok {
			t.Errorf("不应识别 %q：%+v", text, j)
		}
	}
	if _, ok := parsePairing(cmd); ok {
		t.Error("Hub 命令不应当成配对命令")
	}
	web := "agent-cli-x hub join wss://hub.example.org --key abc123"
	if j, ok := parseHubJoin(web); !ok || *j != (HubJoin{Addr: "wss://hub.example.org", Key: "abc123"}) {
		t.Fatalf("WebSocket Hub invitation: %+v", j)
	}
	if j, ok := parseHubJoin(web + " --fingerprint " + fp); ok {
		t.Fatalf("WebSocket Hub invitation with a fingerprint was accepted: %+v", j)
	}
}

func TestReadHubNodes(t *testing.T) {
	home := t.TempDir()
	if n := readHubNodes(home); n == nil || len(n) != 0 {
		t.Fatal(n)
	}
	if err := os.Mkdir(filepath.Join(home, "hub"), 0o755); err != nil {
		t.Fatal(err)
	}
	data := `{"sha256:b":{"name":"b","addrs":["2:1"],"seen":5},"sha256:a":{"name":"a","addrs":["1:1"],"seen":9}}`
	if err := os.WriteFile(filepath.Join(home, "hub", "nodes.json"), []byte(data), 0o600); err != nil {
		t.Fatal(err)
	}
	if n := readHubNodes(home); len(n) != 2 || n[0].Name != "a" || n[1].Addrs[0] != "2:1" || n[0].Seen != 9 {
		t.Fatalf("%+v", n)
	}
}

func TestParseError(t *testing.T) {
	var e *CLIError
	err := parseError("[agent-cli-x: note]\r\nerror[fingerprint]: line1\r\nline2\r\n", errors.New("exit 106"))
	if !errors.As(err, &e) || e.Code != "fingerprint" || e.Detail != "line1\nline2" {
		t.Fatalf("%#v", err)
	}
	if err := parseError("", errors.New("exit 1")); err.Error() != "exit 1" {
		t.Fatal(err)
	}
	// upgrade / restart 的失败原因在 stdout 里
	out := []byte(`{"exit_code":100,"results":[{"peer":"a","error":{"error":{"code":"connect","message":"refused"}}}]}`)
	if err := resultError(out, errors.New("exit 100")); !errors.As(err, &e) || e.Code != "connect" {
		t.Fatal(err)
	}
	if err := resultError([]byte(`{"exit_code":0,"results":[{"ms":1}]}`), nil); err != nil {
		t.Fatal(err)
	}
}

func TestReadAudit(t *testing.T) {
	dir := t.TempDir()
	write := func(name string, lines ...string) {
		if err := os.WriteFile(filepath.Join(dir, name), []byte(strings.Join(lines, "\n")+"\n"), 0o600); err != nil {
			t.Fatal(err)
		}
	}
	write("2026-12-01.jsonl",
		`{"ts":"2026-12-01T01:00:00Z","ip":"1.1.1.1","caller":"a","op":"write","ok":true,"detail":{"path":"p:x","op_id":"w1"}}`,
		`{"ts":"2026-12-01T02:00:00Z","ip":"1.1.1.1","caller":"a","op":"edit","ok":true,"detail":{"path":"p:y","op_id":"e1"}}`, `坏行`)
	write("2026-12-02.jsonl",
		`{"ts":"2026-12-02T01:00:00Z","ip":"1.1.1.1","caller":"a","op":"rollback","ok":true,"detail":{"op_id":"w1"}}`,
		`{"ts":"2026-12-02T02:00:00Z","ip":"1.1.1.1","caller":"a","op":"exec","ok":false,"detail":{"cmd":"`+strings.Repeat("长", 1000)+`","code":1}}`)
	got, err := readAudit(dir, 10)
	if err != nil || len(got) != 4 {
		t.Fatalf("%v %v", got, err)
	}
	if got[0].Op != "exec" || len([]rune(got[0].Text)) != 401 || got[0].Undo {
		t.Errorf("%+v", got[0])
	}
	if e := got[2]; e.OpID != "e1" || !e.Undo || e.Undone {
		t.Errorf("edit 应可撤销：%+v", e)
	}
	if w := got[3]; w.Undo || !w.Undone {
		t.Errorf("write 应已撤销：%+v", w)
	}
	if got, _ := readAudit(dir, 1); len(got) != 1 {
		t.Errorf("上限不生效")
	}
	if got, err := readAudit(filepath.Join(dir, "none"), 5); err != nil || got == nil {
		t.Errorf("没有日志目录时应返回空列表：%v %v", got, err)
	}
}

func TestMonitorTransitions(t *testing.T) {
	m := newMonitor(&CLI{})
	m.machines["a"] = &Machine{Name: "a", Addr: "x", State: "unknown"}
	refused := &CLIError{Code: "connect", Detail: "refused"}
	info := json.RawMessage(`{"version":"0.0.28","os":"linux","running_jobs":2}`)
	step := func(raw json.RawMessage, err error, state, title string) {
		t.Helper()
		v, got, _ := m.apply("a", raw, err)
		if v.State != state || got != title {
			t.Fatalf("状态 %s、通知 %q；期望 %s、%q", v.State, got, state, title)
		}
	}
	step(nil, refused, "offline", "") // 启动时就离线，不算掉线
	step(info, nil, "online", "a 恢复在线")
	step(nil, refused, "online", "") // 一次抖动
	step(info, nil, "online", "")
	step(nil, refused, "online", "")
	step(nil, refused, "offline", "a 掉线了")
	step(nil, refused, "offline", "")
	step(nil, &CLIError{Code: "auth", Detail: "bad token"}, "error", "")
	if m.Snapshot()[0].ErrorCode != "auth" {
		t.Fatal("授权失败应能触发重新授权")
	}
	step(nil, &CLIError{Code: "fingerprint"}, "error", "")
	if m.Snapshot()[0].ErrorCode != "fingerprint" {
		t.Fatal("指纹冲突应要求核对身份")
	}
	step(info, nil, "online", "")
	if m.Snapshot()[0].ErrorCode != "" {
		t.Fatal("连接恢复后应清除错误代码")
	}
	if v, _, _ := m.apply("gone", info, nil); v.Name != "" {
		t.Fatal("已移除的机器不应写回")
	}
}

func TestArguments(t *testing.T) {
	for _, bad := range []string{"", " ", "--force", "a\nb", "@all", "a,b"} {
		if checkPeer(bad) == nil {
			t.Errorf("应拒绝 %q", bad)
		}
	}
	if err := checkPeer("windows-10.189"); err != nil {
		t.Error(err)
	}
	for path, want := range map[string]string{`D:\code\My App`: "my-app", `D:\`: "work", `D:\项目`: "work", `D:\code\web_ui`: "web_ui"} {
		if got := suggestName(path); got != want {
			t.Errorf("%s → %s", path, got)
		}
	}
}

func TestSkills(t *testing.T) {
	home := t.TempDir()
	if err := os.Mkdir(filepath.Join(home, ".codex"), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := installSkill(home, "claude", []byte("a\nb\n")); err != nil {
		t.Fatal(err)
	}
	if installSkill(home, "../x", nil) == nil {
		t.Error("应拒绝未知助手")
	}
	got := listSkills(home, []byte("a\r\nb"))
	if got[0].State != "current" || got[1].State != "missing" || !got[1].Present || got[2].Present {
		t.Errorf("%+v", got)
	}
	if got := listSkills(home, []byte("c")); got[0].State != "different" {
		t.Errorf("%+v", got[0])
	}
}

func TestUpdater(t *testing.T) {
	body := []byte("new program")
	sum := fmt.Sprintf("%x  %s\n", sha256.Sum256(body), updateAsset("0.0.29"))
	latest, withAsset := "v0.0.29", true
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch {
		case r.URL.Path == "/releases/latest":
			http.Redirect(w, r, "/releases/tag/"+latest, http.StatusFound)
		case withAsset && r.URL.Path == "/releases/download/v0.0.29/"+updateAsset("0.0.29"):
			_, _ = w.Write(body)
		case withAsset && r.URL.Path == "/releases/download/v0.0.29/"+updateAsset("0.0.29")+".sha256":
			_, _ = w.Write([]byte(sum))
		default:
			http.NotFound(w, r)
		}
	}))
	defer srv.Close()
	exe := filepath.Join(t.TempDir(), "app.exe")
	if err := os.WriteFile(exe, []byte("old"), 0o755); err != nil {
		t.Fatal(err)
	}
	u := newUpdater("0.0.28", exe)
	u.base = srv.URL
	ctx := context.Background()
	if v, err := u.Check(ctx); err != nil || v != "0.0.29" {
		t.Fatal(v, err)
	}
	good := sum
	called := false
	u.beforeReplace = func(string) error { called = true; return errors.New("window unavailable") }
	sum = strings.Repeat("0", 64)
	if err := u.Apply(ctx, "0.0.29", nil); err == nil {
		t.Fatal("校验不通过时应拒绝")
	}
	if b, _ := os.ReadFile(exe); string(b) != "old" {
		t.Fatal("校验失败后不应改动程序")
	}
	if called {
		t.Fatal("校验失败不应启动更新窗口")
	}
	sum = good
	if err := u.Apply(ctx, "0.0.29", nil); err == nil || !called {
		t.Fatal("更新窗口未就绪时应中止")
	}
	if b, _ := os.ReadFile(exe); string(b) != "old" {
		t.Fatal("窗口启动失败后不应替换程序")
	}
	u.beforeReplace = nil
	if err := u.Apply(ctx, "0.0.29", nil); err != nil {
		t.Fatal(err)
	}
	if b, _ := os.ReadFile(exe); string(b) != string(body) {
		t.Fatalf("%q", b)
	}
	withAsset = false
	if v, err := u.Check(ctx); err != nil || v != "" {
		t.Fatal("没有桌面版附件时不应提示更新", v, err)
	}
	latest = "v0.0.28"
	if v, err := u.Check(ctx); err != nil || v != "" {
		t.Fatal(v, err)
	}
	if u.Apply(ctx, "0.0.27", nil) == nil {
		t.Fatal("不应降级")
	}
}

func TestRelayPairAndAudit(t *testing.T) {
	p, ok := parsePairing("agent-cli-x peer add dev hub:// --token t --fingerprint sha256:" + strings.Repeat("ab", 32))
	if !ok || p.Addr != "hub://" || p.Fingerprint == "" {
		t.Fatal("中继配对命令解析失败")
	}
	seen := visits([]Activity{
		{TS: "3", IP: "hub:127.0.0.1", Caller: "a", Op: "pair", Text: "via-hub", OK: true},
		{TS: "2", IP: "127.0.0.1", Caller: "a", OK: true},
		{TS: "1", IP: "hub:invalid", Caller: "a", OK: true},
	})
	if len(seen) != 1 || seen[0].hostname != "via-hub" {
		t.Fatal(seen)
	}
}

func TestBootRequiresConfiguredService(t *testing.T) {
	t.Setenv("AGENT_CLI_X_HOME", t.TempDir())
	// A nil CLI ensures no command, UAC request or firewall change is attempted.
	if err := (&Desk{}).SetBoot(context.Background(), true); err == nil {
		t.Fatal("unconfigured service should not be registered")
	}
}
