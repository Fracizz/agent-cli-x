package main

import (
	"cmp"
	"strings"

	"github.com/egoist/mygo/ui"
)

// overviewText 是机器页横幅的两行文字：能用的机器数，以及任务、离线和本机状态。
func (s *nativeApp) overviewText() (heading, detail string) {
	online, down, jobs := 0, 0, 0
	for _, m := range s.machines {
		jobs += m.Jobs
		switch m.State {
		case "online":
			online++
		case "offline", "error":
			down++
		}
	}
	switch {
	case len(s.machines) == 0:
		heading = T("还没有机器")
	case online > 0:
		heading = T("%d 台机器可以使用", online)
	case down < len(s.machines):
		heading = T("正在检查机器…")
	default:
		heading = T("没有在线的机器")
	}
	var parts []string
	if jobs > 0 {
		parts = append(parts, T("%d 个任务运行中", jobs))
	}
	if down > 0 {
		parts = append(parts, T("%d 台离线", down))
	}
	parts = append(parts, T("本机 %s：%s", s.localName(), s.healthSummary()))
	return heading, strings.Join(parts, " · ")
}

func (s *nativeApp) localName() string {
	return cmp.Or(str(asMap(s.overview.Self)["node_name"]), s.overview.Hostname, T("本机"))
}

func (s *nativeApp) deviceBanner(c *ui.Context) {
	white, from, to := ui.Hex("#ffffff"), ui.Hex("#1259c7"), ui.Hex("#2f9be8")
	if c.Theme().Dark {
		from, to = ui.Hex("#154a94"), ui.Hex("#1f77b5")
	}
	heading, detail := s.overviewText()
	button := func(key, label string, solid bool, fn func()) {
		b := ui.ButtonBase(c.Key(key)).Height(36).Shrink(0).Padding(0, 16).Gap(7).Radius(18).Center().Label(label).FocusRingColor(white).Disabled(s.busy)
		bg, fg := white.Alpha(.2), white
		if b.Hovered() {
			bg = white.Alpha(.3)
		}
		if solid {
			bg, fg = white, from
			if b.Hovered() {
				bg = white.Mix(from, .1)
			}
		}
		b.Background(bg).Children(func() {
			if solid {
				ui.Icon(c, iconPlus).Size(16, 16).TextColor(fg)
			}
			ui.Text(c, label).FontWeight(600).TextColor(fg).SingleLine()
		})
		if b.Clicked() {
			fn()
		}
	}
	art := float32(380)
	if s.compact {
		art = 300
	}
	ui.Row(c).FillWidth().Height(148).Shrink(0).Radius(18).Clip().LinearGradient(ui.LinearGradient{From: from, To: to, Angle: 100}).Children(func() {
		ui.Column(c).Grow(1).MinWidth(0).FillHeight().Padding(0, 0, 0, 28).Gap(6).Justify(ui.Center).Children(func() {
			ui.Text(c, heading).FillWidth().FontSize(26).FontWeight(700).TextColor(white).SingleLine()
			ui.Text(c, detail).FillWidth().TextColor(white.Alpha(.92)).SingleLine().Tooltip(detail)
			ui.Row(c).Gap(10).Margin(10, 0, 0, 0).Children(func() {
				button("add-machine", T("添加机器"), true, func() { s.addDialog(nil, "") })
				button("invite-machine", T("邀请访问本机"), false, func() { s.inviteDialog("", nil) })
			})
		})
		s.bannerArt(c, art, from)
	})
}

// bannerArt 画本机连到前几台机器，离线的用虚线和半透明图标。
func (s *nativeApp) bannerArt(c *ui.Context, width float32, ink ui.Color) {
	machines := deviceState{}.visible(s.machines)
	spots := [][2]float32{{.5, .22}, {.70, .42}, {.55, .76}, {.89, .19}, {.85, .76}}
	white, shade := ui.Hex("#ffffff"), ui.Hex("#06295c")
	ui.Box(c).Width(width).FillHeight().Shrink(0).Draw(func(p *ui.Painter, r ui.Rect) {
		x, y := r.X+r.W*.23, r.Y+r.H/2
		n := min(len(machines), len(spots))
		for i, m := range machines[:n] {
			nx, ny := r.X+r.W*spots[i][0], r.Y+r.H*spots[i][1]
			path := (&ui.Path{}).MoveTo(x+34, y).CubeTo(x+76, y, nx-56, ny, nx, ny)
			if m.State != "online" {
				path.Dash(0, 5, 5)
			}
			p.StrokePath(path, 2, white.Alpha(.55))
		}
		screen := ui.Rect{X: x - 40, Y: y - 30, W: 80, H: 54}
		p.Shadow(screen, 9, 0, 6, 16, 0, shade.Alpha(.35))
		p.Fill(screen, white, 9)
		p.Fill(ui.Rect{X: x - 34, Y: y - 24, W: 68, H: 42}, ui.Hex("#cfe5fc"), 5)
		p.Fill(ui.Rect{X: x - 6, Y: y + 24, W: 12, H: 9}, ui.Hex("#d5e6f8"), 0)
		p.Fill(ui.Rect{X: x - 20, Y: y + 32, W: 40, H: 5}, white, 2.5)
		p.StrokePath((&ui.Path{}).MoveTo(x-22, y-14).LineTo(x-13, y-6).LineTo(x-22, y+2), 3, ink)
		p.Line(x-6, y+4, x+10, y+4, 3, ink)
		for i, m := range machines[:n] {
			node := ui.Rect{X: r.X + r.W*spots[i][0] - 17, Y: r.Y + r.H*spots[i][1] - 17, W: 34, H: 34}
			bg := white
			if m.State != "online" {
				bg = white.Alpha(.5)
			}
			p.Shadow(node, 10, 0, 4, 10, 0, shade.Alpha(.25))
			p.Fill(node, bg, 10)
			p.Icon(deviceIcon(m.OS), ui.Rect{X: node.X + 8, Y: node.Y + 8, W: 18, H: 18}, ink)
		}
	})
}
