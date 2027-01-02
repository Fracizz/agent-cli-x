package main

import (
	"cmp"
	"crypto/sha256"
	"maps"
	"net"
	"regexp"
	"slices"
	"strings"
	"time"

	"github.com/egoist/mygo"
	"github.com/egoist/mygo/transfer"
	"github.com/egoist/mygo/ui"
)

type pairingState struct {
	tokens   []tokenInfo
	revision uint64
	problem  string
	offered  [32]byte
	notice   *pairPrompt
}

type pairPrompt struct {
	text, action string
	until        time.Time
	open         func()
}

func (s *nativeApp) showPairPrompt(text, action string, open func()) {
	s.pair.notice = &pairPrompt{text, action, time.Now().Add(12 * time.Second), open}
}

func (s *nativeApp) pairNotice(c *ui.Context) {
	p := s.pair.notice
	if p == nil {
		return
	}
	remaining := time.Until(p.until)
	if remaining <= 0 {
		s.pair.notice = nil
		return
	}
	c.After(remaining)
	card(c, func() {
		row(c, func() {
			group(c, func() { body(c, p.text) })
			s.btn(c, "pair-offer", p.action, "primary", func() {
				s.pair.notice = nil
				p.open()
			})
			s.btn(c, "pair-dismiss", T("关闭"), "quiet", func() { s.pair.notice = nil })
		})
	})
}

// A fingerprint may identify several local aliases. Only an exact alias
// breaks a tie, and a pasted name alone never authorizes an overwrite.
func pairTarget(list []Machine, p Pairing) *Machine {
	if p.Fingerprint == "" {
		return nil
	}
	var first *Machine
	count := 0
	for i := range list {
		m := &list[i]
		if !strings.EqualFold(m.Fingerprint, p.Fingerprint) {
			continue
		}
		if m.Name == p.Name {
			return m
		}
		first = m
		count++
	}
	if count == 1 {
		return first
	}
	return nil
}

func (s *nativeApp) ownPairing(p *Pairing) bool {
	return p.Fingerprint != "" && strings.EqualFold(str(asMap(s.overview.Self)["fingerprint"]), p.Fingerprint)
}

// Read only recognized commands. A clipboard suggestion can only open a
// review dialog; never connect, register a machine, or join automatically.
func (s *nativeApp) offerClipboard() {
	if !mygo.App.IsReady() || s.modal != nil || s.busy || s.machines == nil {
		return
	}
	p := s.d.ClipboardPairing()
	if p == nil {
		j := s.d.ClipboardHub()
		if j == nil {
			return
		}
		id := sha256.Sum256([]byte(j.Key))
		if id == s.pair.offered {
			return
		}
		go func() {
			if s.d.Hub(s.ctx).Joined {
				return
			}
			s.post(func() {
				if s.modal != nil || s.pair.offered == id {
					return
				}
				fresh := s.d.ClipboardHub()
				if fresh == nil || *fresh != *j {
					return
				}
				s.pair.offered = id
				s.showPairPrompt(T("剪贴板里有 Hub 的加入命令"), T("加入"), func() { s.joinHubDialog(j) })
			})
		}()
		return
	}
	id := sha256.Sum256([]byte(p.Token))
	if p.Fingerprint == "" || s.ownPairing(p) || s.pair.offered == id {
		return
	}
	name, target, action := p.Name, "", T("添加")
	if m := pairTarget(s.machines, *p); m != nil {
		if m.ErrorCode != "auth" {
			return
		}
		name, target, action = m.Name, m.Name, T("重新授权")
	}
	s.pair.offered = id
	s.showPairPrompt(T("剪贴板里有 %s 的配对命令", name), action, func() { s.addDialog(p, target) })
}

func missingPairIP(addr string) bool {
	return strings.HasPrefix(addr, "peer-ip.invalid:") || strings.HasPrefix(addr, "<local-IP>:")
}

func pairDefaultName(p Pairing) string {
	if p.Addr == "hub://" || missingPairIP(p.Addr) {
		return p.Name
	}
	host, _, err := net.SplitHostPort(p.Addr)
	if err != nil {
		host = strings.Trim(p.Addr, "[]")
	}
	if strings.Contains(host, ":") {
		return "ip6-" + strings.NewReplacer(":", "-", "%", "-").Replace(host)
	}
	return host
}

func (s *nativeApp) addDialog(found *Pairing, target string) {
	s.pair.notice = nil
	heading := T("添加机器")
	var fixed *Machine
	if target != "" {
		i := slices.IndexFunc(s.machines, func(m Machine) bool { return m.Name == target })
		if i < 0 {
			s.fail(errf("机器登记已变化，请刷新后重新核对"))
			return
		}
		m := s.machines[i]
		fixed = &m
		heading = T("更新 %s 的邀请", m.Name)
	}
	if found == nil && mygo.App.IsReady() {
		if clip := s.d.ClipboardPairing(); clip != nil && !s.ownPairing(clip) && (fixed == nil || strings.EqualFold(clip.Fingerprint, fixed.Fingerprint)) {
			found = clip
		}
	}
	var input, previous, name, remark string
	if found != nil {
		input = found.command()
	}
	var p *Pairing
	var old *Machine
	var observed, verified, relay bool
	pinTarget := func() {
		old = fixed
		if old == nil && p != nil {
			if match := pairTarget(s.machines, *p); match != nil {
				snapshot := *match
				old = &snapshot
			}
		}
	}
	s.dialog(heading, func(c *ui.Context) {
		s.field(c, "pair-command", T("粘贴对方“邀请访问本机”生成的命令"), T("agent-cli-x peer add …"), &input, true)
		if input != previous {
			previous = input
			p = s.d.ParsePairing(input)
			observed, verified, relay = false, false, false
			name, remark = "", ""
			pinTarget()
		}
		if p == nil {
			if strings.TrimSpace(input) != "" {
				note(c, T("没有认出配对命令。请完整复制对方给的那一行，它以 agent-cli-x peer add 开头。"))
			}
			return
		}
		if p.Fingerprint == "" {
			muted(c, T("命令里没有指纹"))
			body(c, p.Addr)
			s.btn(c, "pair-read", T("读取对方的指纹"), "", func() {
				request, parsed := *p, p
				var fp string
				s.run(func() error {
					var err error
					fp, err = s.d.SeenFingerprint(s.ctx, request)
					return err
				}, func() {
					if p != parsed {
						return
					}
					p.Fingerprint, observed, verified = fp, true, false
					pinTarget()
				})
			})
			return
		}
		changed := old != nil && !strings.EqualFold(p.Fingerprint, old.Fingerprint)
		action, kind := T("连接并添加"), "primary"
		if old != nil {
			action = T("更新邀请")
			body(c, T("更新 %s 的连接，保留名称和备注。", old.Name))
		} else {
			s.field(c, "pair-name", T("名称（可选）"), pairDefaultName(*p), &name, false)
			muted(c, T("留空使用对端 IP，配对时会告知对方本机电脑名。"))
		}
		muted(c, T("地址"))
		body(c, p.Addr)
		if !relay && missingPairIP(p.Addr) {
			note(c, T("请把邀请中的占位地址换成对方可访问的 IP，或选择仅通过 Hub 连接。"))
		}
		if !relay && p.Fallback != "" {
			muted(c, T("连接失败时依次尝试 %s", strings.ReplaceAll(p.Fallback, ",", "、")))
		}
		if changed {
			action, kind = T("替换并重新配对"), "destroy"
			note(c, T("机器身份已变化。请和对方核对新指纹，无法确认时请取消。"))
			muted(c, T("原指纹"))
			body(c, old.Fingerprint)
			muted(c, T("新指纹"))
		} else {
			muted(c, T("指纹"))
		}
		body(c, p.Fingerprint)
		if changed || observed {
			s.toggle(c, "pair-verify", T("我已和对方核对，指纹一致"), T("对方可在“健康”页看到自己的指纹"), verified, false, func(on bool) { verified = on })
		}
		if p.Addr != "hub://" {
			s.toggle(c, "pair-relay", T("仅通过 Hub 连接"), T("双方需加入同一 Hub，对方需开启中继。"), relay, false, func(on bool) { relay = on })
		}
		if old == nil {
			s.field(c, "pair-remark", T("备注"), T("可选，例如：测试环境数据库"), &remark, false)
		}
		row(c, func() {
			spacer(c)
			s.btn(c, "pair-cancel", T("取消"), "quiet", s.closeDialog)
			if (changed || observed) && !verified || !relay && missingPairIP(p.Addr) {
				ui.Button(c.Key("pair-confirm"), action).Disabled(true)
				return
			}
			s.btn(c, "pair-confirm", action, kind, func() {
				request := *p
				var expected string
				if old != nil {
					request.Name, expected = old.Name, old.Fingerprint
				} else {
					request.Name = cmp.Or(strings.TrimSpace(name), pairDefaultName(request))
				}
				if relay {
					request.Addr = "hub://"
				}
				s.registerPair(request, remark, expected)
			})
		})
	})
}

func (s *nativeApp) registerPair(p Pairing, remark, previous string) {
	s.run(func() error {
		return s.d.AddMachine(s.ctx, p, remark, previous)
	}, func() {
		s.closeDialog()
		s.pair.offered = sha256.Sum256([]byte(p.Token))
		if previous == "" {
			s.toast(T("已添加 %s", p.Name))
		} else {
			s.toast(T("已更新 %s 的邀请", p.Name))
		}
		s.reload()
		// Load the new alias before probing it. A failed status refresh
		// should never prompt a second submission of a successful change.
		go func(alias string) {
			if _, err := s.d.Machines(s.ctx); err != nil {
				return
			}
			r, err := s.d.Inspect(s.ctx, alias)
			if err != nil {
				return
			}
			m, _ := r["machine"].(Machine)
			if m.State != "online" {
				return
			}
			s.post(func() {
				if !s.overview.Initialized || (m.Reverse != nil && !m.Reverse.Access) {
					s.showPairPrompt(T("已连接 %s", alias), T("邀请它访问本机"), func() { s.inviteBack(cmp.Or(m.NodeName, alias)) })
				}
			})
		}(p.Name)
	})
}

func (s *nativeApp) inviteBack(who string) {
	if !s.overview.Initialized {
		s.welcome(func() { s.inviteBack(who) })
		return
	}
	var tokens []tokenInfo
	s.run(func() error {
		var err error
		tokens, err = s.d.Tokens(s.ctx)
		return err
	}, func() {
		for _, t := range tokens {
			if t.Name == who && t.Expired {
				s.inviteDialog(who, &t)
				return
			}
		}
		s.inviteDialog(who, nil)
	})
}

func (s *nativeApp) inviteDialog(who string, renewal *tokenInfo) {
	s.pair.notice = nil
	if !s.overview.Initialized {
		s.welcome(func() { s.inviteDialog(who, renewal) })
		return
	}
	heading, action, kind := T("邀请访问本机"), T("生成邀请"), "primary"
	name, noRelay := "", true
	options := inviteOptions{renew: renewal != nil}
	permanent := renewal != nil && renewal.Expires == ""
	period := 0
	periods := []string{T("4 小时"), T("8 小时"), T("7 天"), T("30 天"), T("90 天")}
	if renewal != nil {
		heading, action, kind = T("重新邀请 %s", pairInviteName(*renewal)), T("生成新邀请"), "destroy"
		name, noRelay = renewal.Name, renewal.NoRelay
		options.restricted = renewal.Restricted != nil
	}
	s.dialog(heading, func(c *ui.Context) {
		if renewal != nil {
			note(c, T("生成后旧邀请会在几秒内失效。保留原访问限制，请将新邀请私下发给对方。"))
		} else {
			s.field(c, "invite-name", T("给谁用（可选）"), cmp.Or(who, T("留空使用对方 IP")), &name, false)
			muted(c, T("留空后，连接时自动显示对方 IP 和电脑名。"))
		}
		if !permanent {
			ui.Segmented(c.Key("invite-period"), &period, periods...).Label(T("有效期")).Disabled(s.busy)
		}
		hours := []int{4, 8, 168, 720, 2160}[period]
		if permanent {
			hours = 0
		}
		if hours == 0 {
			muted(c, T("长期")+" · "+T("一直有效，可随时在“访问权限”中撤销。"))
		} else {
			muted(c, T("到期自动失效。如果没有其他长期访问者，本机服务届时也会一起停止。"))
		}
		s.toggle(c, "invite-relay", T("不允许借道本机访问其他机器"), T("对方在本机执行命令时，不能使用本机保存的其他机器的令牌"), noRelay, renewal != nil, func(on bool) { noRelay = on })
		s.toggle(c, "invite-restricted", T("受限模式"), T("防止误查本机时间、时区和身份，禁用代理、桌面和远程管理。命令仍可自由执行。"), options.restricted, renewal != nil, func(on bool) { options.restricted = on })
		if options.restricted {
			if renewal != nil {
				muted(c, renewal.Restricted.summary())
				muted(c, T("续签保留签发时的权限，不会重新加载现场配置。"))
			} else {
				s.inviteRestrictions(c, &options)
			}
		}
		note(c, T("对方可以用你的身份在本机执行命令，请只邀请信任的人。"))
		row(c, func() {
			spacer(c)
			s.btn(c, "invite-cancel", T("取消"), "quiet", s.closeDialog)
			s.btn(c, "invite-create", action, kind, func() {
				alias := strings.TrimSpace(name)
				opts := options
				opts.noRelay = noRelay
				var result any
				s.run(func() error {
					var err error
					result, err = s.d.Invite(s.ctx, alias, hours, opts)
					return err
				}, func() {
					s.inviteResult(asMap(result))
				})
			})
		})
	})
}

func (s *nativeApp) inviteRestrictions(c *ui.Context, opts *inviteOptions) {
	s.preferenceOptions(c, "invite-preset", T("受限预设"), opts.preset,
		[]string{"", "strict", "developer", "custom"},
		[]string{T("默认"), T("严格"), T("开发"), T("自定义")},
		func(value string) { opts.preset = value })
	if opts.preset == "custom" {
		s.field(c, "invite-profile", T("配置名称"), T("填写本机配置中的名称"), &opts.profile, false)
		muted(c, T("工作区和权限取自 config.toml 的 [policy.profiles.名称]。分享前请核对签发结果。"))
		return
	}
	s.field(c, "invite-workspace", T("工作区名称"), T("留空使用默认工作区"), &opts.workspace, false)
	folders := asMap(asMap(s.overview.Self)["workspaces"])
	if len(folders) == 0 {
		muted(c, T("没有指定目录，默认开放你的用户目录"))
	} else if path := str(folders[strings.TrimSpace(opts.workspace)]); path != "" {
		muted(c, path)
	}
	if opts.preset == "" {
		muted(c, T("默认使用该工作区的现场配置。未指定默认配置时使用严格预设。"))
	} else {
		muted(c, T("内置预设允许上传，禁止批量下载。"))
	}
	muted(c, T("Windows 上开发预设也禁止读取项目 .env。系统沙箱仅限 Linux。"))
}

func (s *nativeApp) copyInvite(cmd string) bool {
	if !mygo.App.IsReady() {
		return false
	}
	if err := mygo.Clipboard.Write(transfer.TextData(cmd), mygo.ClipboardOptions{Concealed: true}); err != nil {
		s.fail(err)
		return false
	}
	return true
}

func restrictedPreview(result map[string]any) string {
	p := asMap(result["restricted"])
	if p == nil {
		return ""
	}
	return restrictedProfile{
		Workspace:      str(p["workspace"]),
		Preset:         str(p["preset"]),
		Upload:         p["upload"] == true,
		Download:       p["download"] == true,
		ReadProjectEnv: p["read_project_env"] == true,
		Sandbox:        p["sandbox"] == true,
	}.summary()
}

func (p restrictedProfile) summary() string {
	right := func(v bool) string {
		if v {
			return T("允许")
		}
		return T("禁止")
	}
	access := T("受限工作区 %s · 上传%s · 批量下载%s", p.Workspace, right(p.Upload), right(p.Download))
	if p.Sandbox {
		p.Preset = "sandbox"
	}
	if p.Preset == "" {
		return access
	}
	return access + "\n" + T("预设 %s · 项目 .env 读取%s（仅 Unix，仍受路径规则限制）", p.Preset, right(p.ReadProjectEnv))
}

// Keep the one-time command in the open dialog if clipboard access or
// starting the service fails. Neither retry should mint a second token.
func (s *nativeApp) inviteResult(result map[string]any) {
	cmd := str(result["pair_command"])
	if cmd == "" {
		s.closeDialog()
		s.fail(errf("没有取得邀请命令"))
		return
	}
	s.pair.offered = sha256.Sum256([]byte(str(result["token"])))
	expiry := ""
	if expires := str(result["expires"]); expires != "" {
		expiry = T("%s 失效。", pairWhen(expires))
	}
	type address struct{ host, command string }
	var addresses []address
	automatic := cmd
	var missingIP bool
	if p, ok := parsePairing(cmd); ok {
		missingIP = missingPairIP(p.Addr)
		if host, port, err := net.SplitHostPort(p.Addr); err == nil {
			addresses = append(addresses, address{host, p.singleAddress(p.Addr)})
			for _, other := range array(result["other_ips"]) {
				h := str(other)
				addr := net.JoinHostPort(strings.Trim(h, "[]"), port)
				addresses = append(addresses, address{h, p.singleAddress(addr)})
			}
		}
	}
	var copied bool
	copyCommand := func() { copied = s.copyInvite(cmd) }
	var starting bool
	var startError string
	start := func() {
		starting, startError = true, ""
		go func() {
			err := s.d.Fix(s.ctx, []string{"local serve"})
			s.post(func() {
				starting = false
				if err != nil {
					startError = err.Error()
				}
				s.reload()
			})
		}()
	}
	s.dialog(T("邀请访问本机"), func(c *ui.Context) {
		if copied {
			badge(c, T("已复制"), true)
		}
		if missingIP {
			note(c, T("未找到可分享的 IPv4 地址。请把 peer-ip.invalid 换成本机可达的 IP，或让对方通过 Hub 中继连接。"))
		} else {
			body(c, T("把下面这行发给对方，在对方的 agent-cli-x 里点“添加机器”。"))
		}
		if preview := restrictedPreview(result); preview != "" {
			muted(c, preview)
			if path := str(result["workspace_path"]); path != "" {
				muted(c, path)
			}
		}
		ui.TextArea(c.Key("invite-output"), &cmd).Label(T("邀请命令")).FillWidth().Height(116).ReadOnly(true)
		if starting {
			muted(c, T("正在启动本机服务…"))
		}
		if startError != "" {
			note(c, startError)
			s.btn(c, "invite-start", T("重新启动本机服务"), "", start)
		}
		if len(addresses) > 1 {
			muted(c, T("旧版客户端可选择单个地址复制"))
			ui.Row(c).FillWidth().Gap(6).Wrap().Children(func() {
				if automatic != addresses[0].command {
					kind := ""
					if cmd == automatic {
						kind = "primary"
					}
					s.btn(c, "invite-ip-auto", T("自动选择"), kind, func() { cmd = automatic; copyCommand() })
				}
				for _, a := range addresses {
					kind := ""
					if cmd == a.command {
						kind = "primary"
					}
					s.btn(c, "invite-ip-"+a.host, a.host, kind, func() { cmd = a.command; copyCommand() })
				}
			})
		}
		note(c, T("命令里含有令牌，只显示这一次，请私下发送。%s", expiry))
		row(c, func() {
			spacer(c)
			s.btn(c, "invite-copy", T("再次复制"), "", copyCommand)
			s.btn(c, "invite-done", T("完成"), "primary", s.closeDialog)
		})
	})
	copyCommand()
	if str(result["serve"]) == "not_running" {
		start()
	}
	s.reload()
	s.loadAccess()
}

var pairGuest = regexp.MustCompile(`^acx-guest-[0-9a-f]{16}$`)

func pairInviteName(t tokenInfo) string {
	if !pairGuest.MatchString(t.Name) {
		return t.Name
	}
	return cmp.Or(t.IP, t.Hostname, T("等待连接 · %s", t.Name[len(t.Name)-4:]))
}

func pairWhen(timestamp string) string {
	t, err := time.Parse(time.RFC3339, timestamp)
	if err != nil {
		return timestamp
	}
	return t.Local().Format("2006-01-02 15:04")
}

func pairRemaining(t tokenInfo, now time.Time) string {
	expiry, err := time.Parse(time.RFC3339, t.Expires)
	if t.Expired || (err == nil && !expiry.After(now)) {
		return T("已过期")
	}
	if err != nil {
		return ""
	}
	mins := int((expiry.Sub(now) + time.Minute - 1) / time.Minute)
	if mins >= 60 {
		return T("剩余 %d 小时 %d 分钟", mins/60, mins%60)
	}
	return T("剩余 %d 分钟", mins)
}

func (s *nativeApp) loadAccess() {
	if s.page != "access" || !s.overview.Initialized {
		return
	}
	s.pair.revision++
	revision := s.pair.revision
	go func() {
		tokens, err := s.d.Tokens(s.ctx)
		s.post(func() {
			if s.page != "access" || revision != s.pair.revision {
				return
			}
			s.pair.problem = ""
			if err != nil {
				s.pair.problem = err.Error()
				return
			}
			s.pair.tokens = tokens
		})
	}()
}

func (s *nativeApp) accessActions(c *ui.Context) {
	s.btn(c, "access-refresh", T("刷新"), "quiet", s.loadAccess)
	s.btn(c, "access-invite", T("邀请访问本机"), "primary", func() { s.inviteDialog("", nil) })
}

func (s *nativeApp) accessPage(c *ui.Context) {
	if !s.overview.Initialized {
		card(c, func() {
			title(c, T("本机还没有开放访问"))
			muted(c, T("现在只能连接其他机器。完成一次设置后，其他机器也能访问本机。"))
			row(c, func() { s.btn(c, "access-welcome", T("开始设置"), "primary", func() { s.welcome(nil) }) })
		})
		return
	}
	if s.pair.problem != "" {
		note(c, s.pair.problem)
	}
	card(c, func() {
		title(c, T("访问者"))
		muted(c, T("每人一个令牌，撤销后几秒内失效"))
		if s.pair.tokens == nil && s.pair.problem == "" {
			muted(c, T("读取中…"))
		}
		for _, t := range s.pair.tokens {
			line(c)
			if t.Name == defaultToken {
				body(c, T("默认令牌"))
				muted(c, T("初始化时生成，保存在 config.toml"))
				continue
			}
			s.accessVisitor(c, t)
		}
	})
	folders := asMap(asMap(s.overview.Self)["workspaces"])
	card(c, func() {
		row(c, func() {
			group(c, func() {
				title(c, T("开放的目录"))
				muted(c, T("文件类操作只能访问这些目录；执行命令不受此限制"))
			})
			s.btn(c, "access-add-dir", T("添加目录"), "", func() { s.pickAccessFolder(folders) })
		})
		if len(folders) == 0 {
			line(c)
			body(c, "home")
			muted(c, T("没有指定目录，默认开放你的用户目录"))
		}
		for _, name := range slices.Sorted(maps.Keys(folders)) {
			path := str(folders[name])
			line(c)
			row(c, func() {
				group(c, func() { body(c, name); muted(c, path) })
				s.btn(c, "access-stop-"+name, T("停止开放"), "quiet", func() {
					warn := ""
					if len(folders) == 1 {
						warn = T("\n\n这是最后一个目录，移除后会改为开放你的整个用户目录。")
					}
					s.confirm(T("停止开放 %s？", name), T("%s\n\n只是不再允许访问，目录里的文件不受影响。本机服务会重启几秒。%s", path, warn), T("停止开放"), true, func() {
						s.run(func() error { return s.d.RemoveFolder(s.ctx, name) }, func() {
							s.reload()
							s.toast(T("已停止开放 %s", name))
						})
					})
				})
			})
		}
	})
}

func (s *nativeApp) accessVisitor(c *ui.Context, t tokenInfo) {
	name := pairInviteName(t)
	var details []string
	if pairGuest.MatchString(t.Name) && t.IP != "" && t.Hostname != "" {
		details = append(details, t.Hostname)
	}
	if t.Created != "" {
		details = append(details, T("%s 签发", pairWhen(t.Created)))
	}
	if t.Restricted != nil {
		details = append(details, T("受限工作区 %s", t.Restricted.Workspace))
	}
	if t.NoRelay {
		details = append(details, T("不可借道"))
	}
	if t.Expires != "" {
		details = append(details, T("%s 到期", pairWhen(t.Expires)))
	}
	row(c, func() {
		group(c, func() {
			body(c, name)
			muted(c, strings.Join(details, " · "))
			if remaining := pairRemaining(t, time.Now()); remaining != "" {
				row(c, func() { badge(c, remaining, false) })
			}
		})
		if t.Restricted != nil && !t.Expired {
			s.btn(c, "token-policy-"+t.Name, T("分项授权"), "quiet", func() { s.policyDialog(t) })
		}
		s.btn(c, "token-rotate-"+t.Name, T("重新邀请"), "quiet", func() { s.inviteDialog(t.Name, &t) })
		s.btn(c, "token-revoke-"+t.Name, T("撤销访问"), "danger", func() {
			s.confirm(T("撤销 %s 的访问？", name), T("对方将立即无法访问本机，需要重新邀请才能恢复。"), T("撤销访问"), true, func() {
				s.run(func() error { return s.d.RevokeToken(s.ctx, t.Name) }, func() {
					s.loadAccess()
					s.reload()
					s.toast(T("已撤销 %s", name))
				})
			})
		})
	})
}

func (s *nativeApp) pickAccessFolder(folders map[string]any) {
	var chosen *Folder
	s.run(func() error {
		var err error
		chosen, err = s.d.PickFolder(s.ctx)
		return err
	}, func() {
		if chosen == nil {
			return
		}
		f := *chosen
		for {
			if _, taken := folders[f.Name]; !taken {
				break
			}
			f.Name += "-2"
		}
		s.confirm(T("开放 %s？", f.Name), T("%s\n\n访问者可以读取、新建、修改和删除其中的文件。本机服务会重启几秒。", f.Path), T("开放"), false, func() {
			s.run(func() error { return s.d.AddFolder(s.ctx, f) }, func() {
				s.reload()
				s.toast(T("已开放 %s", f.Name))
			})
		})
	})
}

func (s *nativeApp) policyDialog(t tokenInfo) {
	scope, mode := 0, 0
	reason, ttl := "", "30m"
	s.dialog(T("分项授权"), func(c *ui.Context) {
		body(c, pairInviteName(t))
		muted(c, T("只改变选定接口。允许执行命令时，程序仍可自行读写工作区。"))
		ui.Segmented(c.Key("policy-scope"), &scope, T("执行命令"), T("文件写入"), T("上传"), T("下载"), T("沙箱网络")).Label(T("权限")).Disabled(s.busy)
		ui.Segmented(c.Key("policy-mode"), &mode, T("临时允许"), T("撤销临时授权"), T("锁定")).Label(T("操作")).Disabled(s.busy)
		if mode == 0 {
			s.field(c, "policy-duration", T("有效期"), T("例如 30m、4h 或 90d"), &ttl, false)
		}
		s.field(c, "policy-reason", T("授权原因"), T("填写工单号或原因"), &reason, false)
		row(c, func() {
			spacer(c)
			s.btn(c, "policy-cancel", T("取消"), "quiet", s.closeDialog)
			s.btn(c, "policy-save", T("应用权限"), "primary", func() {
				args := []string{"policy", []string{"grant", "revoke", "lock"}[mode], t.Name, []string{"exec", "write", "upload", "download", "network"}[scope], "--reason", strings.TrimSpace(reason)}
				if mode == 0 {
					args = append(args, "--ttl", strings.TrimSpace(ttl))
				}
				s.run(func() error {
					var result any
					s.d.change.Lock()
					defer s.d.change.Unlock()
					return s.d.cli.query(s.ctx, &result, args...)
				}, func() { s.closeDialog(); s.loadAccess(); s.toast(T("权限已更新")) })
			})
		})
	})
}
