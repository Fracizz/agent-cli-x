package main

import (
	"cmp"
	"github.com/egoist/mygo/ui"
	"time"
)

func navIcon(path string) *ui.SVG {
	return ui.MustParseSVG([]byte(`<svg width="24" height="24" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg"><path fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" d="` + path + `"/></svg>`))
}

var pageIcons = map[string]*ui.SVG{
	"machines": navIcon("M4 5h16v10H4zM9 19h6M12 15v4"),
	"jobs":     navIcon("M5 6l4 4-4 4M12 15h7"),
	"activity": navIcon("M3 12h4l3-8 4 16 3-8h4"),
	"access":   navIcon("M8 15a4 4 0 1 1 3.5-6H21v3h-2v3h-3v-3h-4.5A4 4 0 0 1 8 15zM8 11v.01"),
	"hub":      navIcon("M12 8a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM5 22a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM19 22a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM12 8v4M12 12l-5.2 4.6M12 12l5.2 4.6"),
	"health":   navIcon("M12 21s-8-4.6-8-10.5A4.5 4.5 0 0 1 12 7a4.5 4.5 0 0 1 8 3.5C20 16.4 12 21 12 21z"),
	"settings": navIcon("M4 7h10M18 7h2M4 17h2M10 17h10M14 4.5v5M6 14.5v5"),
}

var osIcons = map[string]*ui.SVG{
	"windows": navIcon("M4 5.5l7-1v7H4zM13 4.2l7-1v8.3h-7zM4 13.5h7v7l-7-1zM13 13.5h7v8.3l-7-1z"),
	"linux":   navIcon("M4 4h16v6H4zM4 14h16v6H4zM8 7v.01M8 17v.01M12 7h4M12 17h4"),
	"macos":   navIcon("M5 5h14v10H5zM2.5 19h19"),
}

var (
	iconBoth = navIcon("M4 9h15M15 5l4 4-4 4M20 16H5M9 12l-4 4 4 4")
	iconOut  = navIcon("M4 12h15M14 7l5 5-5 5")
	iconMore = navIcon("M5 12v.01M12 12v.01M19 12v.01")
)

type navItem struct{ id, label string }

func navPages() []navItem {
	return []navItem{
		{"machines", T("机器")}, {"jobs", T("任务")}, {"access", T("访问权限")}, {"activity", T("活动")}, {"hub", "Hub"}, {"health", T("健康")}, {"settings", T("设置")},
	}
}

func pageHint(page string) string {
	switch page {
	case "machines":
		return T("AI 助手可以操作的电脑和服务器")
	case "jobs":
		return T("AI 助手放到后台执行的命令")
	case "access":
		return T("谁可以访问本机，以及开放了哪些目录")
	case "activity":
		return T("其他机器在本机上做过什么")
	case "hub":
		return T("机器换了 IP 或不在同一网络时，用它互相找到")
	case "health":
		return T("其他机器能否正常访问本机")
	}
	return T("语言、外观、通知和 AI 助手技能")
}

var (
	dayColors, nightColors   = desktopTheme(false), desktopTheme(true)
	daySidebar, nightSidebar = sidebarTheme(false), sidebarTheme(true)
	daySwitch, nightSwitch   = switchTheme(false), switchTheme(true)
)
var desktopLogo, _ = ui.DecodeBitmap(updateIcon)

func (s *nativeApp) view(c *ui.Context) {
	w, _ := c.Size()
	s.compact = w < 1020
	dark := c.Theme().Dark
	switch s.overview.Settings.Theme {
	case "dark":
		dark = true
	case "light":
		dark = false
	}
	side := daySidebar
	if dark {
		side = nightSidebar
		c.SetTheme(nightColors)
	} else {
		c.SetTheme(dayColors)
	}
	t := c.Theme()
	if s.modal == nil && s.ready && c.Shortcut(ui.Ctrl, ui.KeyK) {
		s.palette()
	}
	width, pad := float32(204), float32(24)
	if s.compact {
		width, pad = 184, 14
	}
	heading := ""
	pages := navPages()
	ui.Row(c).Fill().Background(t.Background).Children(func() {
		ui.Themed(c, side).FillHeight().Shrink(0).Children(func() { s.sidebar(c, pages, width) })
		for _, p := range pages {
			if s.page == p.id {
				heading = p.label
			}
		}
		var actions, content func(*ui.Context)
		switch s.page {
		case "machines":
			actions, content = s.devicesActions, s.devicesPage
		case "jobs", "activity":
			actions, content = s.historyActions, s.historyPage
		case "access":
			actions, content = s.accessActions, s.accessPage
		case "hub":
			actions, content = s.hubActions, s.hubPage
		case "health":
			actions, content = s.healthActions, s.healthPage
		case "settings":
			content = s.settingsPage
		}
		ui.Column(c).Grow(1).MinWidth(0).FillHeight().Children(func() {
			ui.Row(c).FillWidth().Height(80).Padding(0, pad).Gap(8).AlignItems(ui.Center).Children(func() {
				ui.Column(c).Grow(1).MinWidth(0).Gap(3).Children(func() {
					ui.Text(c, heading).FontSize(20).FontWeight(650).SingleLine()
					if !s.compact {
						hint := pageHint(s.page)
						ui.Text(c, hint).FillWidth().FontSize(13).TextColor(t.TextMuted).SingleLine().Tooltip(hint)
					}
				})
				if s.busy {
					muted(c, T("处理中…"))
				}
				if s.ready && actions != nil {
					actions(c)
				}
			})
			ui.Scroll(c.Key("page-"+s.page)).Fill().Gap(14).Padding(0, pad, 22, pad).Children(func() {
				if !s.ready {
					muted(c, T("正在加载…"))
					return
				}
				s.pairNotice(c)
				o := s.overview
				if o.Error != "" {
					note(c, o.Error)
				}
				if o.Outdated {
					card(c, func() {
						row(c, func() {
							group(c, func() {
								body(c, T("本机的 agent-cli-x 是 %s，桌面版需要 %s。更新时本机服务会重启几秒。", o.CLIVersion, o.AppVersion))
							})
							s.btn(c, "update-cli", T("立即更新"), "primary", func() {
								s.run(func() error { return s.d.UpdateCLI(s.ctx) }, func() { s.reload(); s.toast(T("本机 agent-cli-x 已更新")) })
							})
						})
					})
				}
				if content != nil {
					content(c)
				}
			})
		})
	})
	s.drawDialog(c)
	if left := time.Until(s.until); left > 0 && s.notice != "" {
		ui.Column(c).Absolute().Right(22).Bottom(20).MaxWidth(w-260).Background(t.Text).Padding(12, 16).Radius(10).Children(func() { ui.Text(c, s.notice).MaxLines(5).TextColor(t.Surface).Selectable() })
		c.After(left)
	}
}

func (s *nativeApp) sidebar(c *ui.Context, pages []navItem, width float32) {
	t := c.Theme()
	ui.Column(c).Width(width).FillHeight().Padding(16, 10, 12, 10).Gap(2).Background(t.Background).Border(1, t.Border).BorderWidth(0, 1, 0, 0).Children(func() {
		ui.Row(c).Gap(10).Padding(2, 8, 4, 8).AlignItems(ui.Center).Children(func() {
			ui.Image(c, desktopLogo).Size(28, 28)
			ui.Text(c, "Agent CLI X").SingleLine().FontSize(15).FontWeight(650).TextColor(t.Text)
		})
		for _, p := range pages {
			section := ""
			switch p.id {
			case "machines":
				section = T("远程机器")
			case "access":
				section = T("本机")
			case "settings":
				spacer(c)
			}
			if section != "" {
				ui.Text(c, section).FontSize(12).TextColor(t.TextMuted).Padding(12, 10, 4, 10).SingleLine()
			}
			s.navButton(c, p)
		}
		if s.update != "" {
			s.btn(c, "update", T("更新到 %s", s.update), "primary", s.updateDialog)
		}
		s.localStatus(c)
	})
}

func (s *nativeApp) navButton(c *ui.Context, p navItem) {
	t := c.Theme()
	b := ui.ButtonBase(c.Key("nav-"+p.id)).FillWidth().Height(36).Shrink(0).Padding(0, 10).Gap(10).Radius(7).AlignItems(ui.Center).Justify(ui.Start).Label(p.label).Disabled(s.busy)
	if b.Clicked() {
		s.goPage(p.id)
	}
	text, icon, weight := t.TextMuted, t.TextMuted, 450
	switch {
	case p.id == s.page:
		text, icon, weight = t.Text, t.Success, 600
		b.Background(t.Background.Mix(t.Text, .12))
	case b.Hovered():
		text, icon = t.Text, t.Text
		b.Background(t.SurfaceHover)
	}
	b.Children(func() {
		ui.Icon(c, pageIcons[p.id]).Size(17, 17).TextColor(icon)
		ui.Text(c, p.label).FontWeight(weight).TextColor(text).SingleLine()
		if p.id != "jobs" {
			return
		}
		running := 0
		for _, m := range s.machines {
			running += m.Jobs
		}
		if running > 0 {
			spacer(c)
			ui.Textf(c, "%d", running).FontSize(12).TextColor(text).SingleLine().Tooltip(T("%d 个正在运行", running))
		}
	})
}

// localStatus 始终显示本机能否被访问，点击进入健康页。
func (s *nativeApp) localStatus(c *ui.Context) {
	t := c.Theme()
	b := ui.ButtonBase(c.Key("local")).FillWidth().Shrink(0).Margin(6, 0, 0, 0).Padding(9, 10).Gap(10).Radius(8).AlignItems(ui.Center).Border(1, t.Background.Mix(t.Text, .14)).Label(T("查看本机健康状况"))
	if b.Hovered() {
		b.Background(t.SurfaceHover)
	}
	b.Children(func() {
		ui.Box(c).Size(8, 8).Radius(4).Shrink(0).Background(s.healthColor(t))
		name := cmp.Or(str(asMap(s.overview.Self)["node_name"]), s.overview.Hostname, T("本机"))
		group(c, func() {
			ui.Text(c, name).FillWidth().SingleLine().FontWeight(600).TextColor(t.Text).Tooltip(name)
			ui.Text(c, s.healthSummary()).FontSize(12).TextColor(t.TextMuted).MaxLines(2)
		})
	})
	if b.Clicked() {
		s.goPage("health")
	}
}
