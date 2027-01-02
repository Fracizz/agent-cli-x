package main

import (
	"bufio"
	"context"
	"crypto/rand"
	"encoding/json"
	"errors"
	"fmt"
	"log"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"sync"
	"time"

	"github.com/egoist/mygo"
)

type windowContextKey struct{}

func nativeWindow(ctx context.Context) *mygo.Window {
	w, _ := ctx.Value(windowContextKey{}).(*mygo.Window)
	return w
}

type progressContextKey struct{}

type Progress struct {
	Done  int64 `json:"done"`
	Total int64 `json:"total"`
}

// Desk 供原生窗口使用，业务操作统一交由 CLI 执行。
type Desk struct {
	cli     *CLI
	monitor *Monitor
	updater *Updater

	mu       sync.Mutex
	settings Settings
	// startupErr 是启动时放置 CLI 失败的原因，在界面上说明。
	startupErr string
	// languageChanged 在切换语言后更新页面以外的文字（托盘菜单）。
	languageChanged func()
	// change 串行执行会改动本机环境的操作：初始化、更新、修复。
	change   sync.Mutex
	updating bool
}

// 参数以数组传给子进程，不经过 shell；仍拒绝以 - 开头的值，避免被当成选项。
func checkArg(what, v string) error {
	if strings.TrimSpace(v) == "" {
		return errf("请填写%s", T(what))
	}
	if strings.HasPrefix(v, "-") || strings.ContainsAny(v, "\r\n\x00") {
		return errf("%s包含不支持的字符", T(what))
	}
	return nil
}

// checkPeer 只接受单台已登记的机器，@all 和逗号列表不允许从界面传入。
func checkPeer(name string) error {
	if err := checkArg("机器名称", name); err != nil {
		return err
	}
	if strings.ContainsAny(name, ",@") {
		return errf("%s包含不支持的字符", T("机器名称"))
	}
	return nil
}

// Overview 是界面启动时需要的全部本机状态。
type Overview struct {
	AppVersion  string   `json:"appVersion"`
	CLIPath     string   `json:"cliPath"`
	CLIVersion  string   `json:"cliVersion"`
	Outdated    bool     `json:"outdated"`
	Initialized bool     `json:"initialized"`
	Home        string   `json:"home"`
	Error       string   `json:"error,omitempty"`
	Hostname    string   `json:"hostname"`
	Settings    Settings `json:"settings"`
	OpenAtLogin bool     `json:"openAtLogin"`
	Self        any      `json:"self"`
}

func (d *Desk) Overview(ctx context.Context) Overview {
	d.mu.Lock()
	o := Overview{AppVersion: d.updater.current, CLIPath: d.cli.Path(), Home: homeDir(), Error: d.startupErr, Settings: d.settings}
	d.mu.Unlock()
	o.Hostname, _ = os.Hostname()
	o.OpenAtLogin = mygo.App.OpenAtLogin()
	if o.CLIPath == "" {
		return o
	}
	o.CLIVersion = d.cli.version(ctx)
	cmp, ok := compareVersions(o.CLIVersion, o.AppVersion)
	o.Outdated = !ok || cmp < 0
	if d.initialized() {
		o.Initialized = true
		var self any
		if d.cli.query(ctx, &self, "whoami") == nil {
			o.Self = self
		}
	}
	return o
}

// initialized 表示本机设置过、可以被其他机器访问。
func (d *Desk) initialized() bool {
	_, err := os.Stat(filepath.Join(homeDir(), "config.toml"))
	return err == nil
}

// UpdateCLI 把本机的 CLI 更新到内嵌版本，并重启正在运行的 serve。
func (d *Desk) UpdateCLI(ctx context.Context) error {
	d.change.Lock()
	defer d.change.Unlock()
	log.Printf("开始更新本机 CLI：%s", d.cli.Path())
	err := d.cli.updateCLI(ctx)
	if err != nil {
		log.Printf("更新本机 CLI 失败：%s", err)
		return err
	}
	d.mu.Lock()
	d.startupErr = ""
	d.mu.Unlock()
	return nil
}

// ---------- 首次使用 ----------

type Folder struct {
	Name string `json:"name"`
	Path string `json:"path"`
}

type StartOptions struct {
	Name      string   `json:"name"`
	Folders   []Folder `json:"folders"`
	Autostart bool     `json:"autostart"`
	Skills    []string `json:"skills"`
}

// Start 完成首次设置：初始化、启动 serve、自启与防火墙（一次 UAC）、安装技能。
// 后面几步失败不影响已完成的部分，以提示返回，用户可在“健康”页重试。
func (d *Desk) Start(ctx context.Context, opts StartOptions) ([]string, error) {
	d.change.Lock()
	defer d.change.Unlock()
	if err := checkArg("本机名称", opts.Name); err != nil {
		return nil, err
	}
	args := []string{"--json", "init", "--name", opts.Name}
	var system []Folder
	for _, f := range opts.Folders {
		if err := checkArg("目录名称", f.Name); err != nil {
			return nil, err
		}
		// C 盘默认只读，init 之后用 workspace add 单独放开这个目录
		if strings.EqualFold(filepath.VolumeName(f.Path), "C:") {
			system = append(system, f)
			continue
		}
		args = append(args, "--workspace", f.Name+"="+filepath.ToSlash(f.Path))
	}
	if _, err := d.cli.run(ctx, callTimeout, "", args...); err != nil {
		return nil, err
	}
	warnings := []string{}
	warn := func(what string, err error) {
		if err != nil {
			log.Printf("首次设置：%s失败：%s", what, err)
			warnings = append(warnings, errf("%s没有完成\n%w", what, err).Error())
		}
	}
	for _, f := range system {
		_, err := d.cli.run(ctx, callTimeout, "", "--json", "workspace", "add", f.Name, filepath.ToSlash(f.Path), "--allow", "rcud")
		warn(T("开放目录 %s", f.Name), err)
	}
	if opts.Autostart {
		_, err := d.cli.run(ctx, slowTimeout, "", "--json", "autostart", "enable", "--firewall", "--uac")
		warn(T("开机自启和防火墙设置"), err)
	}
	_, err := d.cli.run(ctx, callTimeout, "", "--json", "serve")
	warn(T("启动服务"), err)
	for _, id := range opts.Skills {
		warn(T("安装技能"), d.InstallSkill(ctx, id))
	}
	return warnings, nil
}

// suggestName 从目录路径给出工作区名称。
func suggestName(path string) string {
	name := regexp.MustCompile(`[^A-Za-z0-9_-]+`).ReplaceAllString(filepath.Base(filepath.Clean(strings.ReplaceAll(path, `\`, "/"))), "-")
	name = strings.ToLower(strings.Trim(name, "-_"))
	if len(name) < 2 {
		return "work"
	}
	return name
}

// PickFolder 选择一个目录；取消时返回 nil。
func (d *Desk) PickFolder(ctx context.Context) (*Folder, error) {
	paths, err := mygo.Dialog.Open(mygo.OpenDialogOptions{Parent: nativeWindow(ctx), Title: T("选择要开放的项目目录"), Directory: true})
	if err != nil || len(paths) == 0 {
		return nil, err
	}
	return &Folder{Name: suggestName(paths[0]), Path: paths[0]}, nil
}

// CheckSync 只读预演。取回方向也会核对只存在于对端的文件，无需开启删除。
// 本机目录必须由用户选择，页面不能直接指定要发给对端的目录清单。
func (d *Desk) CheckSync(ctx context.Context, peer, dest string) (any, error) {
	if err := errors.Join(checkPeer(peer), checkArg("对端目录", dest)); err != nil {
		return nil, err
	}
	paths, err := mygo.Dialog.Open(mygo.OpenDialogOptions{Parent: nativeWindow(ctx), Title: T("选择上次同步的本机目录"), Directory: true})
	if err != nil || len(paths) == 0 {
		return nil, err
	}
	var result struct {
		Local     string   `json:"local"`
		Conflicts []string `json:"conflicts"`
		Count     int      `json:"conflicts_count"`
		Denied    int      `json:"denied_count"`
	}
	d.cli.peers.RLock()
	defer d.cli.peers.RUnlock()
	err = d.cli.query(ctx, &result, "sync", peer, paths[0], dest, "--dry-run", "--pull")
	return result, err
}

// ---------- 机器 ----------

func (d *Desk) Machines(ctx context.Context) ([]Machine, error) { return d.monitor.List(ctx) }

func (d *Desk) Refresh(ctx context.Context) ([]Machine, error) { return d.monitor.Refresh(ctx) }

// Inspect 重新查询一台机器，返回状态和完整信息。
func (d *Desk) Inspect(ctx context.Context, name string) (map[string]any, error) {
	if err := checkPeer(name); err != nil {
		return nil, err
	}
	m := d.monitor.Probe(ctx, name)
	var info any
	if raw := d.monitor.info(name); raw != nil {
		_ = json.Unmarshal(raw, &info)
	}
	return map[string]any{"machine": m, "info": info}, nil
}

func (d *Desk) ParsePairing(text string) *Pairing {
	p, _ := parsePairing(text)
	return p
}

// ClipboardPairing 在剪贴板里恰好有配对命令时返回它，其余内容不读给页面。
func (d *Desk) ClipboardPairing() *Pairing { return d.ParsePairing(mygo.Clipboard.ReadText()) }

func (d *Desk) Copy(text string) { mygo.Clipboard.WriteText(text) }

// SeenFingerprint 取得该地址实际的证书指纹，供配对命令没带指纹时人工核对。
func (d *Desk) SeenFingerprint(ctx context.Context, p Pairing) (string, error) {
	if err := errors.Join(checkPeer(p.Name), checkArg("地址", p.Addr)); err != nil {
		return "", err
	}
	_, err := d.cli.run(ctx, callTimeout, p.Token, "peer", "add", p.Name, p.Addr, "--token", "-")
	if e := new(CLIError); errors.As(err, &e) && e.Code == "fingerprint" {
		if fp := regexp.MustCompile(`sha256:[0-9a-f]{64}`).FindString(e.Detail); fp != "" {
			return fp, nil
		}
	}
	if err == nil {
		err = errf("没有取得指纹")
	}
	return "", err
}

// previous 是用户在更新邀请时核对过的原指纹。普通添加不能覆盖已有名称。
func (d *Desk) AddMachine(ctx context.Context, p Pairing, remark, previous string) error {
	if err := errors.Join(checkPeer(p.Name), checkArg("地址", p.Addr), checkArg("令牌", p.Token), checkArg("指纹", p.Fingerprint)); err != nil {
		return err
	}
	d.cli.peers.Lock()
	defer d.cli.peers.Unlock()
	var list []Machine
	if err := d.cli.query(ctx, &list, "peer", "list"); err != nil {
		return err
	}
	if err := checkPairTarget(list, p.Name, previous); err != nil {
		return err
	}
	// peer add 会先验证指纹和令牌，成功后才写回。省略 --remark 保留当前备注。
	args := p.addArgs()
	if remark = strings.TrimSpace(remark); previous == "" && remark != "" {
		args = append(args, "--remark="+remark)
	}
	_, err := d.cli.run(ctx, callTimeout, p.Token, args...)
	if e := new(CLIError); errors.As(err, &e) && e.Code == "bad_request" && strings.HasPrefix(e.Detail, "All pairing addresses belong to this machine.") {
		return errf("邀请中的地址都指向本机。请让对方提供其他 IP，或选择仅通过 Hub 连接。")
	}
	return err
}

func (d *Desk) SetRemark(ctx context.Context, name, remark string) error {
	if err := checkPeer(name); err != nil {
		return err
	}
	d.cli.peers.Lock()
	defer d.cli.peers.Unlock()
	_, err := d.cli.run(ctx, callTimeout, "", "--json", "peer", "set", name, "--remark="+strings.TrimSpace(remark))
	return err
}

func (d *Desk) RemoveMachine(ctx context.Context, name string) error {
	if err := checkPeer(name); err != nil {
		return err
	}
	d.cli.peers.Lock()
	defer d.cli.peers.Unlock()
	_, err := d.cli.run(ctx, callTimeout, "", "peer", "remove", name)
	return err
}

// UpgradeMachine 升级对端：同为 Windows x64 时直接推送本机版本，否则从 GitHub 取对应平台的版本。
func (d *Desk) UpgradeMachine(ctx context.Context, name string) error {
	if err := checkPeer(name); err != nil {
		return err
	}
	args := []string{"--json", "upgrade", name}
	if i := slices.IndexFunc(d.monitor.Snapshot(), func(m Machine) bool { return m.Name == name }); i < 0 {
		return errf("没有这台机器：%s", name)
	} else if m := d.monitor.Snapshot()[i]; m.OS != "windows" || m.Arch != "x86_64" {
		args = append(args, "--latest")
	}
	return d.each(ctx, args...)
}

func (d *Desk) RestartMachine(ctx context.Context, name string) error {
	if err := checkPeer(name); err != nil {
		return err
	}
	return d.each(ctx, "--json", "restart", name)
}

// each 执行 upgrade / restart：失败原因在 stdout 的 results 里，不在 stderr。
func (d *Desk) each(ctx context.Context, args ...string) error {
	d.cli.peers.RLock()
	defer d.cli.peers.RUnlock()
	out, err := d.cli.run(ctx, slowTimeout, "", args...)
	return resultError(out, err)
}

func resultError(out []byte, err error) error {
	var v struct {
		Results []struct {
			Error struct {
				Error struct {
					Code    string `json:"code"`
					Message string `json:"message"`
				} `json:"error"`
			} `json:"error"`
		} `json:"results"`
	}
	if json.Unmarshal(out, &v) != nil {
		return err
	}
	for _, r := range v.Results {
		if e := r.Error.Error; e.Message != "" {
			return &CLIError{Code: e.Code, Detail: e.Message}
		}
	}
	return err
}

// ---------- 邀请与令牌 ----------

type inviteOptions struct {
	noRelay, renew, restricted bool
	workspace, preset, profile string
}

func inviteArgs(name string, hours int, opts inviteOptions) ([]string, error) {
	name = strings.TrimSpace(name)
	if name == "" && !opts.renew {
		// 首次连接前不知道对方的 IP。保持每份邀请独立，撤销时不依赖 IP。
		var id [8]byte
		rand.Read(id[:])
		name = fmt.Sprintf("acx-guest-%x", id)
	}
	if err := checkPeer(name); err != nil {
		return nil, err
	}
	args := []string{"token", "add", name}
	if opts.renew {
		if name == defaultToken {
			return nil, errf("不能重新签发默认令牌")
		}
		args[1] = "rotate"
	}
	switch hours {
	case 0:
	case 4, 8, 168, 720, 2160:
		if !opts.renew {
			args = append(args, "--code")
		}
		args = append(args, "--ttl", fmt.Sprintf("%dh", hours))
	default:
		return nil, errf("新授权最长 90 天")
	}
	if opts.restricted && !opts.renew {
		switch opts.preset {
		case "":
			args = append(args, "--restricted")
		case "strict", "developer":
			args = append(args, "--preset", opts.preset)
		case "custom":
			profile := strings.TrimSpace(opts.profile)
			if err := checkArg("配置名称", profile); err != nil {
				return nil, err
			}
			args = append(args, "--profile", profile)
		default:
			return nil, errf("不支持此受限预设")
		}
		// A named profile selects its own workspace. A value from a
		// previously selected preset must never override that choice.
		if ws := strings.TrimSpace(opts.workspace); opts.preset != "custom" && ws != "" {
			if err := checkPeer(ws); err != nil {
				return nil, err
			}
			args = append(args, "--workspace", ws)
		}
	}
	if !opts.renew {
		if opts.noRelay {
			args = append(args, "--no-relay")
		} else if opts.restricted {
			// The CLI bars restricted callers from relaying by default.
			args = append(args, "--allow-relay")
		}
	}
	return args, nil
}

func (d *Desk) Invite(ctx context.Context, name string, hours int, opts inviteOptions) (any, error) {
	args, err := inviteArgs(name, hours, opts)
	if err != nil {
		return nil, err
	}
	d.change.Lock()
	defer d.change.Unlock()
	var v any
	err = d.cli.query(ctx, &v, args...)
	return v, err
}

func (d *Desk) Tokens(ctx context.Context) ([]tokenInfo, error) {
	var tokens []tokenInfo
	if err := d.cli.query(ctx, &tokens, "token", "list"); err != nil {
		return nil, err
	}
	// 审计记录不可用时仍允许撤销访问。
	list, _ := readAudit(filepath.Join(homeDir(), "audit"), relationHistory)
	attachVisits(tokens, visits(list))
	return tokens, nil
}

func (d *Desk) RevokeToken(ctx context.Context, name string) error {
	if err := checkPeer(name); err != nil {
		return err
	}
	d.change.Lock()
	defer d.change.Unlock()
	_, err := d.cli.run(ctx, callTimeout, "", "--json", "token", "remove", name)
	return err
}

// ---------- 任务 ----------

type JobList struct {
	Jobs   []Job    `json:"jobs"`
	Failed []string `json:"failed"`
}

// Jobs 汇总所有在线机器的后台任务，新的在前。
func (d *Desk) Jobs(ctx context.Context) JobList {
	var (
		mu  sync.Mutex
		wg  sync.WaitGroup
		out = JobList{Jobs: []Job{}, Failed: []string{}}
	)
	slots := make(chan struct{}, probeParallel)
	seen := map[string]bool{} // 同一台机器可能用多个名称登记
	for _, m := range d.monitor.Snapshot() {
		if m.State != "online" || seen[m.Fingerprint] {
			continue
		}
		seen[m.Fingerprint] = true
		wg.Go(func() {
			slots <- struct{}{}
			defer func() { <-slots }()
			jobs, err := d.cli.jobs(ctx, m.Name, 20)
			mu.Lock()
			defer mu.Unlock()
			if err != nil {
				out.Failed = append(out.Failed, m.Name)
				return
			}
			out.Jobs = append(out.Jobs, jobs...)
		})
	}
	wg.Wait()
	slices.SortFunc(out.Jobs, func(a, b Job) int { return strings.Compare(b.Started, a.Started) })
	slices.Sort(out.Failed)
	return out
}

var jobID = regexp.MustCompile(`^[0-9A-Za-z-]{1,64}$`)

// JobLog 逐行跟随 CLI 输出。取消 ctx 只停止本地跟随，不终止远端任务。
func (d *Desk) JobLog(ctx context.Context, peer, id string, emit func(string, int)) error {
	if err := checkPeer(peer); err != nil {
		return err
	}
	if !jobID.MatchString(id) {
		return errf("任务 ID 不正确")
	}
	cmd, err := d.cli.command(ctx, "job", "logs", peer, id, "--follow", "--full")
	if err != nil {
		return err
	}
	out, err := cmd.StdoutPipe()
	if err != nil {
		return err
	}
	var errOut historyStderr
	cmd.Stderr = &errOut
	cmd.WaitDelay = 2 * time.Second
	if err := cmd.Start(); err != nil {
		return err
	}
	defer out.Close()
	readErr := streamJobLines(ctx, bufio.NewReaderSize(out, 16<<10), emit)
	if readErr != nil {
		_ = cmd.Process.Kill()
	}
	err = cmd.Wait()
	if ctx.Err() != nil {
		return ctx.Err()
	}
	if readErr != nil {
		return readErr
	}
	// 任务自身的失败会作为退出码返回，不是查看日志失败。
	if e := new(CLIError); err != nil && errors.As(parseError(errOut.String(), err), &e) && e.Code != "" {
		return e
	}
	return nil
}

func (d *Desk) KillJob(ctx context.Context, peer, id string) error {
	if err := checkPeer(peer); err != nil {
		return err
	}
	if !jobID.MatchString(id) {
		return errf("任务 ID 不正确")
	}
	_, err := d.cli.run(ctx, callTimeout, "", "--json", "job", "kill", peer, id)
	return err
}

// ---------- 活动 ----------

func (d *Desk) Activity() ([]Activity, error) {
	return readAudit(filepath.Join(homeDir(), "audit"), auditLimit)
}

var operationID = regexp.MustCompile(`^[0-9A-Za-z-]{1,64}$`)

// Undo 撤销别人对本机文件的一次改动。
func (d *Desk) Undo(ctx context.Context, opID string) error {
	if !operationID.MatchString(opID) {
		return errf("操作 ID 不正确")
	}
	_, err := d.cli.run(ctx, slowTimeout, "", "--json", "rollback", "@local", opID)
	return err
}

// ---------- 健康 ----------

func (d *Desk) Health(ctx context.Context) (any, error) {
	var v any
	err := d.cli.query(ctx, &v, "doctor", "--no-peers")
	return v, err
}

// Fix 修复体检发现的问题。checks 是 doctor 的检查项名称；自启和防火墙合并成一次 UAC。
func (d *Desk) Fix(ctx context.Context, checks []string) error {
	d.change.Lock()
	defer d.change.Unlock()
	has := func(s string) bool { return slices.Contains(checks, s) }
	var err error
	switch {
	case has("autostart") && has("firewall"):
		_, err = d.cli.run(ctx, slowTimeout, "", "--json", "autostart", "enable", "--firewall", "--uac")
	case has("autostart"):
		_, err = d.cli.run(ctx, slowTimeout, "", "--json", "autostart", "enable", "--uac")
	case has("firewall"):
		_, err = d.cli.run(ctx, slowTimeout, "", "--json", "firewall", "open", "--uac")
	}
	if has("local serve") {
		_, serveErr := d.cli.run(ctx, callTimeout, "", "--json", "serve")
		err = errors.Join(err, serveErr)
	}
	return err
}

func (d *Desk) AddFolder(ctx context.Context, f Folder) error {
	if err := errors.Join(checkArg("目录名称", f.Name), checkArg("目录", f.Path)); err != nil {
		return err
	}
	d.change.Lock()
	defer d.change.Unlock()
	args := []string{"--json", "workspace", "add", f.Name, filepath.ToSlash(f.Path)}
	if strings.EqualFold(filepath.VolumeName(f.Path), "C:") {
		args = append(args, "--allow", "rcud")
	}
	_, err := d.cli.run(ctx, slowTimeout, "", args...)
	return err
}

func (d *Desk) RemoveFolder(ctx context.Context, name string) error {
	if err := checkArg("目录名称", name); err != nil {
		return err
	}
	d.change.Lock()
	defer d.change.Unlock()
	_, err := d.cli.run(ctx, slowTimeout, "", "--json", "workspace", "remove", name)
	return err
}

// ---------- 技能与设置 ----------

func (d *Desk) Skills(ctx context.Context) ([]Skill, error) {
	home, err := os.UserHomeDir()
	if err != nil {
		return nil, err
	}
	text, err := d.cli.skillText(ctx)
	if err != nil {
		return nil, err
	}
	return listSkills(home, text), nil
}

func (d *Desk) InstallSkill(ctx context.Context, id string) error {
	home, err := os.UserHomeDir()
	if err != nil {
		return err
	}
	text, err := d.cli.skillText(ctx)
	if err != nil {
		return err
	}
	return installSkill(home, id, text)
}

func (d *Desk) SaveSettings(s Settings) error {
	d.mu.Lock()
	s.TrayHint = d.settings.TrayHint
	d.settings = s
	d.mu.Unlock()
	applyTheme(s.Theme)
	applyLanguage(s.Language)
	d.languageChanged()
	return saveSettings(s)
}

// Language 返回页面应使用的语言：zh 或 en。
func (d *Desk) Language() string {
	if useEnglish.Load() {
		return "en"
	}
	return "zh"
}

func (d *Desk) SetOpenAtLogin(open bool) error { return mygo.App.SetOpenAtLogin(open) }

// OpenPlace 打开几个固定的位置，页面不能传任意路径。
func (d *Desk) OpenPlace(place string) error {
	switch place {
	case "config":
		mygo.Shell.ShowItemInFolder(filepath.Join(homeDir(), "config.toml"))
		return nil
	case "logs":
		return mygo.Shell.OpenPath(filepath.Join(homeDir(), "serve-logs"))
	}
	return errf("未知位置")
}

func (d *Desk) CheckUpdate(ctx context.Context) (string, error) { return d.updater.Check(ctx) }

// ApplyUpdate 更新桌面版并重新启动。
func (d *Desk) ApplyUpdate(ctx context.Context, version string) error {
	if !mygo.App.IsPackaged() {
		return errf("开发构建不能自动更新")
	}
	d.mu.Lock()
	if d.updating {
		d.mu.Unlock()
		return errf("更新正在进行中")
	}
	d.updating = true
	d.mu.Unlock()
	d.change.Lock()
	defer d.change.Unlock()
	report, _ := ctx.Value(progressContextKey{}).(func(Progress))
	last := time.Time{}
	var session updateSession
	updater := *d.updater
	updater.beforeReplace = func(version string) error {
		var err error
		session, err = showUpdateWindow(updater.exe, updater.current+"  →  "+version)
		return err
	}
	err := updater.Apply(ctx, version, func(done, total int64) {
		if report != nil && (done == total || time.Since(last) > 100*time.Millisecond) {
			last = time.Now()
			report(Progress{Done: done, Total: total})
		}
	})
	if err != nil {
		session.mark("failed")
		d.mu.Lock()
		d.updating = false
		d.mu.Unlock()
		log.Printf("更新桌面版到 %s 失败：%s", version, err)
		return err
	}
	log.Printf("桌面版已更新到 %s，重新启动", version)
	session.mark("restart")
	mygo.App.Relaunch(restartFlag, session.token())
	return nil
}

// notify 发系统通知，用户可在设置中关闭。
func (d *Desk) notify(id, title, body string) {
	d.mu.Lock()
	on := d.settings.Notify
	d.mu.Unlock()
	if on && mygo.NotificationsSupported() {
		if err := mygo.NewNotification(mygo.NotificationOptions{ID: id, Title: title, Body: body}).Show(); err != nil {
			log.Printf("系统通知发送失败：%s", err)
		}
	}
}

func applyTheme(theme string) {
	switch theme {
	case "light":
		mygo.Theme.SetSource(mygo.ThemeLight)
	case "dark":
		mygo.Theme.SetSource(mygo.ThemeDark)
	default:
		mygo.Theme.SetSource(mygo.ThemeSystem)
	}
}

// BootStatus 只在打开设置页时查询。登录托盘和本机服务使用独立启动项。
func (d *Desk) BootStatus(ctx context.Context) (string, error) {
	var v struct {
		State string `json:"autostart"`
	}
	if err := d.cli.query(ctx, &v, "autostart", "status"); err != nil {
		return "", err
	}
	return v.State, nil
}

func (d *Desk) SetBoot(ctx context.Context, on bool) error {
	d.change.Lock()
	defer d.change.Unlock()
	action := "disable"
	want := "missing"
	if on {
		if !d.initialized() {
			return errf("请先完成本机设置")
		}
		action, want = "enable", "enabled"
	}
	if _, err := d.cli.run(ctx, slowTimeout, "", "--json", "autostart", action, "--uac"); err != nil {
		return err
	}
	actual, err := d.BootStatus(ctx)
	if err != nil {
		return err
	}
	if actual != want {
		return errf("自启设置未生效，请检查本机诊断")
	}
	return nil
}
