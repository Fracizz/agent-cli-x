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
	iconPlus = navIcon("M12 5v14M5 12h14")
)

type navItem struct{ id, label string }

func navPages() []navItem {
	return []navItem{
		{"machines", T("机器")}, {"jobs", T("任务")}, {"access", T("访问权限")}, {"activity", T("活动")}, {"hub", "Hub"}, {"health", T("健康")}, {"settings", T("设置")},
	}
}

var dayColors, nightColors = desktopTheme(false), desktopTheme(true)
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
	if dark {
		c.SetTheme(nightColors)
	} else {
		c.SetTheme(dayColors)
	}
	t := c.Theme()
	if s.modal == nil && s.ready && c.Shortcut(ui.Ctrl, ui.KeyK) {
		s.palette()
	}
	pad := float32(28)
	if s.compact {
		pad = 16
	}
	ui.Row(c).Fill().Background(t.Background).Children(func() {
		s.sidebar(c, navPages())
		var actions, content func(*ui.Context)
		switch s.page {
		case "machines":
			actions, content = s.devicesActions, s.devicesPage
		case "jobs", "activity":
			content = s.historyPage
		case "access":
			content = s.accessPage
			if s.overview.Initialized {
				actions = s.accessActions
			}
		case "hub":
			actions, content = s.hubActions, s.hubPage
		case "health":
			content = s.healthPage
			if s.overview.Initialized {
				actions = s.healthActions
			}
		case "settings":
			content = s.settingsPage
		}
		ui.Column(c).Grow(1).MinWidth(0).FillHeight().Padding(20, 0, 0, 0).Children(func() {
			if s.ready && actions != nil {
				ui.Row(c).FillWidth().Shrink(0).Padding(0, pad).Margin(0, 0, 12, 0).Gap(8).AlignItems(ui.Center).Justify(ui.End).Children(func() { actions(c) })
			}
			ui.Scroll(c.Key("page-"+s.page)).Fill().Gap(16).Padding(0, pad, 24, pad).Children(func() {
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
		ui.Column(c).Absolute().Right(22).Bottom(20).MaxWidth(min(w-s.sidebarWidth()-44, 640)).Background(t.Text).Padding(12, 16).Radius(10).Children(func() { ui.Text(c, s.notice).MaxLines(5).TextColor(t.Surface).Selectable() })
		c.After(left)
	}
}

func (s *nativeApp) sidebarWidth() float32 {
	if s.compact {
		return 184
	}
	return 204
}

func (s *nativeApp) sidebar(c *ui.Context, pages []navItem) {
	t := c.Theme()
	ui.Column(c).Width(s.sidebarWidth()).FillHeight().Shrink(0).Padding(16, 12, 12, 12).Gap(4).Background(t.Surface).Border(1, t.Border).BorderWidth(0, 1, 0, 0).Children(func() {
		ui.Row(c).Shrink(0).Gap(10).Padding(2, 6, 4, 6).AlignItems(ui.Center).Children(func() {
			ui.Image(c, desktopLogo).Size(30, 30).Shrink(0)
			ui.Text(c, "Agent CLI X").SingleLine().FontSize(15).FontWeight(700)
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
				if s.busy {
					ui.Text(c, T("处理中…")).Shrink(0).SingleLine().FontSize(13).TextColor(t.TextMuted).Padding(0, 12, 4, 12)
				}
			}
			if section != "" {
				ui.Text(c, section).Shrink(0).SingleLine().FontSize(12).TextColor(t.TextMuted).Padding(12, 12, 4, 12)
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
	b := ui.ButtonBase(c.Key("nav-"+p.id)).FillWidth().Height(38).Shrink(0).Padding(0, 12).Gap(10).Radius(10).AlignItems(ui.Center).Justify(ui.Start).Label(p.label).Disabled(s.busy)
	if b.Clicked() {
		s.goPage(p.id)
	}
	color := t.TextMuted
	switch {
	case p.id == s.page:
		color = t.Accent
		b.Background(t.Surface.Mix(t.Accent, .12))
	case b.Hovered():
		color = t.Text
		b.Background(t.SurfaceHover)
	}
	b.Children(func() {
		ui.Icon(c, pageIcons[p.id]).Size(17, 17).Shrink(0).TextColor(color)
		ui.Text(c, p.label).FontWeight(600).TextColor(color).SingleLine()
		if p.id != "jobs" {
			return
		}
		running := 0
		for _, m := range s.machines {
			running += m.Jobs
		}
		if running > 0 {
			spacer(c)
			ui.Row(c).Height(18).MinWidth(18).Padding(0, 5).Radius(9).Center().Background(t.Accent).Tooltip(T("%d 个正在运行", running)).Children(func() {
				ui.Textf(c, "%d", running).FontSize(11).FontWeight(700).TextColor(t.AccentText).SingleLine()
			})
		}
	})
}

func (s *nativeApp) localName() string {
	return cmp.Or(str(asMap(s.overview.Self)["node_name"]), s.overview.Hostname, T("本机"))
}

// localStatus 始终显示本机能否被访问，点击进入健康页。
func (s *nativeApp) localStatus(c *ui.Context) {
	t := c.Theme()
	name := s.localName()
	b := ui.ButtonBase(c.Key("local")).FillWidth().Shrink(0).Margin(6, 0, 0, 0).Padding(9, 12).Gap(10).Radius(12).AlignItems(ui.Center).Border(1, t.Border).Label(T("查看本机健康状况"))
	if b.Hovered() {
		b.Background(t.SurfaceHover)
	}
	b.Children(func() {
		ui.Box(c).Size(8, 8).Radius(4).Shrink(0).Background(s.healthColor(t))
		group(c, func() {
			ui.Text(c, name).FillWidth().SingleLine().FontSize(13).FontWeight(600).Tooltip(name)
			ui.Text(c, s.healthSummary()).FontSize(12).TextColor(t.TextMuted).MaxLines(2)
		})
	})
	if b.Clicked() {
		s.goPage("health")
	}
}
