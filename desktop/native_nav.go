package main

import (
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

type navItem struct{ id, label string }

func navPages() []navItem {
	return []navItem{
		{"machines", T("机器")}, {"jobs", T("任务")}, {"activity", T("活动")}, {"access", T("访问权限")}, {"hub", "Hub"}, {"health", T("健康")}, {"settings", T("设置")},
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
	width, pad := float32(204), float32(24)
	if s.compact {
		width, pad = 184, 14
	}
	heading := ""
	pages := navPages()
	ui.Row(c).Fill().Background(t.Background).Children(func() {
		ui.Column(c).Width(width).FillHeight().Padding(17, 11, 13, 11).Gap(4).Background(t.Background.Mix(t.Success, 0.045)).Border(1, t.Border).BorderWidth(0, 1, 0, 0).Children(func() {
			ui.Row(c).Gap(9).Padding(4, 8, 15, 8).AlignItems(ui.Center).Children(func() {
				ui.Image(c, desktopLogo).Size(30, 30)
				ui.Text(c, "Agent CLI X").SingleLine().FontSize(16).Bold()
			})
			for _, p := range pages {
				b := ui.ButtonBase(c.Key("nav-"+p.id)).FillWidth().Height(39).Padding(0, 9).Gap(7).Radius(8).AlignItems(ui.Center).Justify(ui.Start).Label(p.label).Disabled(s.busy)
				if b.Clicked() {
					s.goPage(p.id)
				}
				col := t.TextMuted
				if p.id == s.page {
					b.Background(t.Surface).Border(1, t.Border)
					col = t.Success
				} else if b.Hovered() {
					b.Background(t.SurfaceHover)
				}
				b.Children(func() {
					ui.Icon(c, pageIcons[p.id]).Size(18, 18).TextColor(col)
					ui.Text(c, p.label).FontWeight(550).TextColor(col).SingleLine()
					if p.id == "machines" && len(s.machines) > 0 {
						online := 0
						for _, m := range s.machines {
							if m.State == "online" {
								online++
							}
						}
						spacer(c)
						ui.Textf(c, "%d/%d", online, len(s.machines)).FontSize(12).TextColor(t.TextMuted).SingleLine()
					}
				})
			}
			spacer(c)
			if s.update != "" {
				s.btn(c, "update", T("更新到 %s", s.update), "primary", s.updateDialog)
			}
			b := ui.ButtonBase(c.Key("local")).FillWidth().Padding(10).Radius(10).Background(t.Surface).Label(T("查看本机健康状况"))
			b.Children(func() {
				name := str(asMap(s.overview.Self)["node_name"])
				if name == "" {
					name = s.overview.Hostname
				}
				if name == "" {
					name = T("本机")
				}
				group(c, func() {
					ui.Text(c, name).SingleLine().Bold()
					ui.Text(c, s.healthSummary()).FontSize(12).TextColor(t.TextMuted).MaxLines(2)
				})
			})
			if b.Clicked() {
				s.goPage("health")
			}
		})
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
			ui.Row(c).FillWidth().Height(74).Padding(0, pad).Gap(8).AlignItems(ui.Center).Children(func() {
				ui.Text(c, heading).FontSize(22).Bold().SingleLine()
				spacer(c)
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
