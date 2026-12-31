package main

import (
	"crypto/sha256"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/egoist/mygo"
	"github.com/egoist/mygo/ui"
)

func (s *nativeApp) hubActions(c *ui.Context) {
	s.btn(c, "hub-refresh", T("刷新"), "quiet", s.reload)
	if s.hub.Joined || s.hub.Hosting {
		s.btn(c, "hub-invite", T("邀请机器加入"), "primary", s.inviteHubDialog)
	}
}

func hubAgo(seconds int64) string {
	switch {
	case seconds < 60:
		return T("刚刚")
	case seconds < 3600:
		return T("%d 分钟前", seconds/60)
	case seconds < 86400:
		return T("%d 小时前", seconds/3600)
	default:
		return T("%d 天前", seconds/86400)
	}
}

func hubSummary(h HubState, initialized bool) (string, string) {
	switch {
	case h.Error != "":
		return T("连不上 Hub"), T("地址查找和中继暂不可用，仍可直连。")
	case !h.Joined:
		return T("本机还没有加入自己运行的 Hub"), T("点“加入”，让本机也上报地址。")
	case initialized && !h.RelayOnline && (!h.Registered || h.SeenSecs > 1500):
		heading := T("已连接，正在等待本机上报地址")
		if h.Registered {
			heading = T("本机的地址没有及时上报")
		}
		return heading, T("刚加入时需要等十几秒。如果一直这样，请到“健康”页确认本机服务正在运行。")
	}
	heading := T("已连接 Hub")
	if h.Hosting {
		heading = T("Hub 正在本机运行")
	}
	return heading, T("机器换了 IP 后会自动更新，不需要重新配对。")
}

func (s *nativeApp) hubPage(c *ui.Context) {
	h := s.hub
	if !h.Hosting && !h.Joined {
		empty(c, pageIcons["hub"], T("还没有使用 Hub"), T("自建 Hub 可以找回机器的新地址。两台机器无法直连时，在被访问的机器上开启中继，就能通过 Hub 建立端到端加密连接。访问仍需配对。"), func() {
			s.btn(c, "hub-join", T("加入已有的 Hub"), "primary", func() { s.joinHubDialog(nil) })
			s.btn(c, "hub-host", T("在本机运行 Hub"), "", func() {
				s.confirm(T("在本机运行 Hub？"), T("适合一直开机、IP 固定的电脑。Hub 会立即启动，并随开机自动运行。\n\n需要管理员确认，并会为 Hub 添加防火墙放行规则。"), T("开始运行"), false, func() {
					s.run(func() error { return s.d.HostHub(s.ctx) }, func() {
						s.toast(T("Hub 已在本机运行"))
						s.reload()
						s.inviteHubDialog()
					})
				})
			})
		})
		return
	}
	heading, desc := hubSummary(h, s.overview.Initialized)
	card(c, func() {
		row(c, func() {
			group(c, func() { title(c, heading); muted(c, desc) })
			if !h.Joined {
				s.btn(c, "hub-join-local", T("加入"), "primary", func() {
					s.run(func() error {
						invite, err := s.d.InviteHub(s.ctx)
						if err != nil {
							return err
						}
						join, ok := parseHubJoin(invite.Join)
						if !ok {
							return errf("Hub 已启动，但没有取得加入命令")
						}
						join.Addr = hubLocal
						return s.d.JoinHub(s.ctx, *join)
					}, func() { s.afterHubChange(12 * time.Second) })
				})
			}
		})
		if h.Error != "" {
			note(c, h.Error)
		}
	})
	card(c, func() {
		title(c, T("连接"))
		line(c)
		row(c, func() {
			if h.Hosting {
				group(c, func() {
					body(c, T("Hub 由本机运行"))
					muted(c, T("开机自动运行，端口 47822。请保持这台电脑的 IP 不变"))
				})
				s.btn(c, "hub-stop", T("停止运行"), "danger", func() {
					count := ""
					if len(h.Nodes) > 1 {
						count = T("，目前有 %d 台", len(h.Nodes))
					}
					s.confirm(T("停止在本机运行 Hub？"), T("已加入的机器将无法自动查找地址，中继连接也会断开%s。仍可直连。\n\n登记记录会保留，需要一次管理员确认。", count), T("停止运行"), true, func() {
						s.run(func() error { return s.d.UnhostHub(s.ctx) }, func() { s.toast(T("Hub 已停止")); s.reload() })
					})
				})
			} else {
				group(c, func() { body(c, T("Hub 地址")); muted(c, h.Addr) })
				s.btn(c, "hub-leave", T("离开"), "danger", func() {
					s.confirm(T("离开 Hub？"), T("离开后将停止自动查找地址和建立新的中继连接，仍可直连已登记的机器。"), T("离开"), true, func() {
						s.run(func() error { return s.d.LeaveHub(s.ctx) }, func() { s.toast(T("已离开 Hub")); s.reload() })
					})
				})
			}
		})
		if !h.Joined || h.Error != "" {
			return
		}
		if s.overview.Initialized {
			line(c)
			row(c, func() {
				status, action := T("中继已关闭"), T("开启中继")
				if h.RelayEnabled {
					status, action = T("中继未连接，请确认本机服务正在运行"), T("关闭中继")
					if h.RelayOnline {
						status = T("中继在线，已配对的机器可跨网络访问")
					}
				}
				group(c, func() { body(c, T("允许通过 Hub 访问本机")); muted(c, status) })
				s.btn(c, "hub-relay", action, "", func() {
					change := func() {
						s.run(func() error { return s.d.SetHubRelay(s.ctx, !h.RelayEnabled) }, func() { s.afterHubChange(6500 * time.Millisecond) })
					}
					if h.RelayEnabled {
						change()
						return
					}
					s.confirm(T("开启中继"), T("本机会主动连接 Hub。即使服务只监听回环地址，持有有效配对令牌的机器也能通过 Hub 访问本机。"), T("开启"), false, change)
				})
			})
		}
		line(c)
		body(c, T("本机登记的地址"))
		switch {
		case h.Registered:
			muted(c, T("%s，%s上报", strings.Join(h.Addrs, ", "), hubAgo(h.SeenSecs)))
		case s.overview.Initialized:
			muted(c, T("还没有上报"))
		default:
			muted(c, T("本机没有开放访问，不需要上报"))
		}
	})
	if !h.Hosting {
		return
	}
	card(c, func() {
		title(c, T("已加入的机器"))
		muted(c, T("最近 25 分钟内上报过的显示为绿色"))
		if len(h.Nodes) == 0 {
			body(c, T("还没有机器"))
			muted(c, T("点右上角“邀请机器加入”，在每台机器上执行生成的命令"))
		}
		now := time.Now().Unix()
		for _, n := range h.Nodes {
			line(c)
			row(c, func() {
				group(c, func() { body(c, n.Name); muted(c, strings.Join(n.Addrs, ", ")) })
				elapsed := max(0, now-n.Seen)
				badge(c, hubAgo(elapsed), elapsed < 1500)
			})
		}
	})
}

func (s *nativeApp) afterHubChange(delay time.Duration) {
	s.reload()
	time.AfterFunc(delay, func() {
		s.post(func() {
			if s.page == "hub" {
				s.reload()
			}
		})
	})
}

func (s *nativeApp) joinHubDialog(found *HubJoin) {
	s.pair.notice = nil
	if found == nil && mygo.App.IsReady() {
		found = s.d.ClipboardHub()
	}
	var input, prev string
	if found != nil {
		input = "agent-cli-x hub join " + found.Addr + " --key " + found.Key
		if found.Fingerprint != "" {
			input += " --fingerprint " + found.Fingerprint
		}
	}
	var join *HubJoin
	s.dialog(T("加入 Hub"), func(c *ui.Context) {
		s.field(c, "join-hub-command", T("粘贴“邀请机器加入”生成的命令"), T("agent-cli-x hub join …"), &input, true)
		if prev != input {
			prev = input
			join = s.d.ParseHub(input)
		}
		if join != nil {
			muted(c, T("地址"))
			body(c, join.Addr)
			if join.Fingerprint != "" {
				muted(c, T("指纹"))
				body(c, join.Fingerprint)
			}
		} else if strings.TrimSpace(input) != "" {
			note(c, T("没有认出加入命令。请完整复制以 agent-cli-x hub join 开头的那一行。"))
		}
		row(c, func() {
			spacer(c)
			s.btn(c, "join-hub-cancel", T("取消"), "quiet", s.closeDialog)
			if join == nil {
				ui.Button(c.Key("join-hub-confirm"), T("加入")).Disabled(true)
				return
			}
			s.btn(c, "join-hub-confirm", T("加入"), "primary", func() {
				request := *join
				s.run(func() error { return s.d.JoinHub(s.ctx, request) }, func() {
					s.pair.offered = sha256.Sum256([]byte(request.Key))
					s.goPage("hub")
					s.toast(T("已加入 Hub，本机地址将在十几秒内上报"))
					s.afterHubChange(12 * time.Second)
				})
			})
		})
	})
}

func (s *nativeApp) inviteHubDialog() {
	var inv HubInvitation
	s.run(func() error {
		var err error
		inv, err = s.d.InviteHub(s.ctx)
		return err
	}, func() {
		j, ok := parseHubJoin(inv.Join)
		if !ok {
			s.fail(errf("没有取得邀请命令"))
			return
		}
		s.pair.offered = sha256.Sum256([]byte(j.Key))
		hosts := []string{j.Addr}
		for _, h := range inv.OtherIPs {
			if h != "" && !slices.Contains(hosts, h) {
				hosts = append(hosts, h)
			}
		}
		cmd, selected := inv.Join, j.Addr
		var copied bool
		copyCmd := func() { copied = s.copyInvite(cmd) }
		s.dialog(T("邀请机器加入 Hub"), func(c *ui.Context) {
			if copied {
				badge(c, T("已复制"), true)
			}
			body(c, T("在每台机器上执行这一行，或粘贴到它的 Hub 页。"))
			ui.TextArea(c.Key("hub-command"), &cmd).Label(T("邀请命令")).FillWidth().Height(112).ReadOnly(true)
			if len(hosts) > 1 {
				muted(c, T("其他机器连不上时，换一个本机地址"))
				ui.Row(c).FillWidth().Gap(6).Wrap().Children(func() {
					for _, h := range hosts {
						kind := ""
						if selected == h {
							kind = "primary"
						}
						s.btn(c, "hub-ip-"+h, h, kind, func() {
							selected = h
							cmd = strings.Replace(inv.Join, "hub join "+j.Addr+" ", "hub join "+h+" ", 1)
							copyCmd()
						})
					}
				})
			}
			note(c, T("同一条命令可重复使用。密钥可用于地址查询和申请中继连接，访问机器仍需配对。"))
			row(c, func() {
				spacer(c)
				s.btn(c, "hub-copy", T("再次复制"), "", copyCmd)
				s.btn(c, "hub-done", T("完成"), "primary", s.closeDialog)
			})
		})
		copyCmd()
	})
}

func (s *nativeApp) healthSummary() string {
	if !s.overview.Initialized {
		return T("仅连接其他机器")
	}
	if s.healthErr != "" {
		return T("检查失败")
	}
	for _, item := range s.health {
		if str(item["check"]) != "local serve" {
			continue
		}
		switch str(item["status"]) {
		case "fail":
			return T("其他机器无法访问")
		case "ok", "warn":
			return T("可被访问")
		}
	}
	return T("正在检查…")
}

// healthColor 与 healthSummary 对应，只看其他机器能否访问本机。
func (s *nativeApp) healthColor(t *ui.Theme) ui.Color {
	if !s.overview.Initialized {
		return t.TextMuted
	}
	if s.healthErr != "" {
		return t.Danger
	}
	for _, item := range s.health {
		if str(item["check"]) == "local serve" {
			return healthStatusColor(t, str(item["status"]))
		}
	}
	return t.TextMuted
}

func healthStatusColor(t *ui.Theme, status string) ui.Color {
	switch status {
	case "ok":
		return t.Success
	case "warn":
		return t.Warning
	case "fail":
		return t.Danger
	}
	return t.TextMuted
}

func healthLabel(check string) string {
	switch check {
	case "config":
		return T("配置文件")
	case "workspace":
		return T("开放目录")
	case "cert":
		return T("证书指纹")
	case "token":
		return T("访问令牌")
	case "local serve":
		return T("本机服务")
	case "autostart":
		return T("开机自启")
	case "firewall":
		return T("防火墙")
	case "logs":
		return T("日志目录")
	case "hub":
		return "Hub"
	case "background jobs":
		return T("后台任务")
	}
	return check
}

var (
	healthConfigPattern  = regexp.MustCompile(`^(.*) \([^()]*, listening on ([^()]*)\)$`)
	healthDirPattern     = regexp.MustCompile(`^(\S+) = (.*) does not exist`)
	healthTokenPattern   = regexp.MustCompile(`\+ (\d+) caller`)
	healthServicePattern = regexp.MustCompile(`\(([^,]+), pid \d+, started (\S+)\)`)
)

// Keep unknown diagnostics verbatim; even for a translated explanation
// the original CLI detail remains available on hover.
func healthExplanation(check, status, detail string) string {
	switch check {
	case "config":
		if m := healthConfigPattern.FindStringSubmatch(detail); status == "ok" && m != nil {
			return T("%s，监听 %s", m[1], m[2])
		}
	case "workspace":
		if status == "ok" {
			if strings.HasPrefix(detail, "none configured") {
				return T("没有指定目录，默认开放你的用户目录")
			}
			if name, path, ok := strings.Cut(detail, " = "); ok {
				return T("%s：%s", name, path)
			}
		} else if m := healthDirPattern.FindStringSubmatch(detail); m != nil {
			return T("%s：%s 不存在，请在“访问权限”中移除或重建目录", m[1], m[2])
		}
	case "token":
		if m := healthTokenPattern.FindStringSubmatch(detail); m != nil {
			return T("默认令牌，另有 %s 个访问者令牌", m[1])
		}
	case "local serve":
		if m := healthServicePattern.FindStringSubmatch(detail); m != nil {
			return T("正在运行，%s，%s 启动", m[1], pairWhen(m[2]))
		}
		switch {
		case strings.HasPrefix(detail, "no serve"):
			return T("没有运行，其他机器现在无法访问本机")
		case strings.HasPrefix(detail, "running serve is"):
			return T("正在运行的是另一个版本，重启后生效")
		case strings.HasPrefix(detail, "something listens"):
			return T("端口被另一个程序或另一份 agent-cli-x 占用，请先关闭它，或在配置文件中修改 listen")
		}
	case "autostart":
		switch {
		case status == "ok":
			return T("重启电脑后自动运行，无需登录")
		case strings.Contains(detail, "not found"):
			return T("没有设置，重启电脑后其他机器将无法访问")
		case strings.Contains(detail, "is disabled"):
			return T("自启任务被停用了")
		case strings.Contains(detail, "path differs"):
			return T("自启任务指向另一份 agent-cli-x，重启后可能运行旧版本")
		case strings.HasPrefix(detail, "scheduled task"):
			return T("自启任务的设置不完整，长时间运行或使用电池时可能停止")
		}
	case "firewall":
		if status == "ok" {
			if strings.Contains(detail, "is off") {
				return T("Windows 防火墙已关闭，当前不影响连接")
			}
			return T("已允许其他机器连接")
		}
		if status == "warn" {
			return T("没有放行，其他机器可能连不上本机")
		}
	case "hub":
		if status == "ok" {
			if strings.Contains(detail, "inbound relay online") {
				return T("中继在线，已配对的机器可跨网络访问")
			}
			return T("已连接，本机地址变化后其他机器仍能找到")
		}
		return T("请检查 Hub 连接、地址上报和中继状态")
	}
	return detail
}

func healthAction(check, status, detail string) string {
	if status != "fail" && status != "warn" {
		return ""
	}
	switch check {
	case "local serve":
		// Never offer to start a second service over an occupied port.
		if strings.HasPrefix(detail, "no serve") {
			return T("启动")
		}
	case "autostart":
		if strings.HasPrefix(detail, "scheduled task") {
			return T("修复")
		}
		return T("开启")
	case "firewall":
		return T("放行")
	}
	return ""
}

func (s *nativeApp) healthActions(c *ui.Context) {
	s.btn(c, "health-refresh", T("重新检查"), "", s.reload)
}

func (s *nativeApp) healthPage(c *ui.Context) {
	if !s.overview.Initialized {
		s.accessPage(c)
		return
	}
	if s.healthErr != "" {
		note(c, s.healthErr)
		return
	}
	if len(s.health) == 0 {
		muted(c, T("正在检查…"))
		return
	}
	count := 0
	var fixes []string
	for _, item := range s.health {
		check, status, detail := str(item["check"]), str(item["status"]), str(item["detail"])
		if status == "warn" || status == "fail" {
			count++
		}
		if healthAction(check, status, detail) != "" && !slices.Contains(fixes, check) {
			fixes = append(fixes, check)
		}
	}
	card(c, func() {
		row(c, func() {
			group(c, func() {
				if count == 0 {
					title(c, T("一切正常"))
					muted(c, T("其他机器可以随时访问本机，重启后也会自动恢复。"))
				} else {
					title(c, T("有 %d 项需要处理", count))
					if len(fixes) > 0 {
						muted(c, T("可以自动修复，修改系统设置时会请求一次管理员权限。"))
					} else {
						muted(c, T("请按下面的说明处理。"))
					}
				}
			})
			if len(fixes) > 0 {
				s.btn(c, "health-fix-all", T("一键修复"), "primary", func() { s.fixHealth(fixes) })
			}
		})
	})
	card(c, func() {
		for i, item := range s.health {
			if i > 0 {
				line(c)
			}
			check, status, detail := str(item["check"]), str(item["status"]), str(item["detail"])
			id := "health-" + strconv.Itoa(i)
			row(c, func() {
				color := healthStatusColor(c.Theme(), status)
				ui.Box(c).Size(8, 8).Shrink(0).Radius(4).Background(color).Label(status)
				group(c, func() {
					body(c, healthLabel(check))
					ui.Text(c, healthExplanation(check, status, detail)).TextColor(c.Theme().TextMuted).FontSize(13).Selectable().Tooltip(detail)
				})
				if fix := healthAction(check, status, detail); fix != "" {
					s.btn(c, id, fix, "", func() { s.fixHealth([]string{check}) })
				}
				switch check {
				case "hub":
					s.btn(c, id, T("查看"), "quiet", func() { s.goPage("hub") })
				case "config", "logs":
					action := T("打开位置")
					if check == "logs" {
						action = T("打开")
					}
					s.btn(c, id, action, "quiet", func() {
						if err := s.d.OpenPlace(check); err != nil {
							s.fail(err)
						}
					})
				case "cert":
					if status == "ok" {
						s.copy(c, id, T("复制指纹"), detail)
					}
				}
			})
		}
	})
}

func (s *nativeApp) fixHealth(checks []string) {
	var labels []string
	for _, check := range checks {
		labels = append(labels, healthLabel(check))
	}
	text := T("将修复以下项目：%s。", strings.Join(labels, ", "))
	if slices.Contains(checks, "firewall") {
		text += "\n" + T("会为本机服务添加防火墙放行规则。")
	}
	s.confirm(T("修复"), text, T("修复"), false, func() {
		var fixErr error
		var verified bool
		s.run(func() error {
			fixErr = s.d.Fix(s.ctx, checks)
			if fixErr != nil {
				return nil
			}
			report, err := s.d.Health(s.ctx)
			if err != nil {
				return nil
			}
			items := array(asMap(report)["checks"])
			for _, name := range checks {
				if !slices.ContainsFunc(items, func(item any) bool {
					m := asMap(item)
					return str(m["check"]) == name && str(m["status"]) == "ok"
				}) {
					return nil
				}
			}
			verified = true
			return nil
		}, func() {
			s.reload()
			switch {
			case fixErr != nil:
				s.fail(fixErr)
			case verified:
				s.toast(T("已修复"))
			default:
				s.toast(T("请查看重新检查后的结果"))
			}
		})
	})
}
