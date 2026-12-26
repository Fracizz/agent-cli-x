package main

import (
	"github.com/egoist/mygo/ui"
)

// 主色是天蓝，绿色只表示“在线、正常”，避免和按钮混淆。
func desktopTheme(dark bool) *ui.Theme {
	t := ui.LightTheme()
	t.Background = ui.Hex("#eef5fd")
	t.Surface = ui.Hex("#ffffff")
	t.SurfaceHover = ui.Hex("#e8f1fc")
	t.SurfacePressed = ui.Hex("#d9e8fa")
	t.Border = ui.Hex("#d8e5f3")
	t.Text = ui.Hex("#10243b")
	t.TextMuted = ui.Hex("#57697e")
	t.Accent = ui.Hex("#1668dc")
	t.AccentHover = ui.Hex("#125bc4")
	t.AccentPressed = ui.Hex("#0e4da8")
	t.AccentText = ui.Hex("#ffffff")
	t.Success = ui.Hex("#0b7f55")
	t.Warning = ui.Hex("#a86200")
	t.Danger = ui.Hex("#cf3a3a")
	if dark {
		t = ui.DarkTheme()
		t.Background = ui.Hex("#0f1a28")
		t.Surface = ui.Hex("#182738")
		t.SurfaceHover = ui.Hex("#203248")
		t.SurfacePressed = ui.Hex("#294059")
		t.Border = ui.Hex("#2b4058")
		t.Text = ui.Hex("#eaf2fb")
		t.TextMuted = ui.Hex("#9db1c6")
		t.Accent = ui.Hex("#5aa2ff")
		t.AccentHover = ui.Hex("#78b3ff")
		t.AccentPressed = ui.Hex("#4a92ee")
		t.AccentText = ui.Hex("#07182c")
		t.Success = ui.Hex("#4ccb97")
		t.Warning = ui.Hex("#edb04c")
		t.Danger = ui.Hex("#ff8580")
	}
	t.InactiveAccent = t.Accent
	t.FontSize = 14
	t.Radius = 10
	t.Focus = t.Accent
	return t
}

// lift 是卡片的浅阴影，深色模式下靠底色区分层次。
func lift(c *ui.Context, e ui.Element) ui.Element {
	if c.Theme().Dark {
		return e
	}
	return e.Shadow(0, 3, 12, 0, ui.Hex("#0a3266").Alpha(.07))
}

const monoFont = "Cascadia Mono, Consolas"

func card(c *ui.Context, draw func()) {
	t := c.Theme()
	lift(c, ui.Column(c).FillWidth().Shrink(0).Padding(18).Gap(10).Background(t.Surface).Radius(16)).Children(draw)
}
func row(c *ui.Context, draw func()) {
	ui.Row(c).FillWidth().AlignItems(ui.Center).Gap(8).Children(draw)
}
func group(c *ui.Context, draw func()) { ui.Column(c).Grow(1).MinWidth(0).Gap(4).Children(draw) }
func spacer(c *ui.Context)             { ui.Spacer(c) }
func title(c *ui.Context, text string) { ui.Text(c, text).FontSize(16).FontWeight(650) }
func body(c *ui.Context, text string)  { ui.Text(c, text).FontSize(14) }
func muted(c *ui.Context, text string) { ui.Text(c, text).FontSize(13).TextColor(c.Theme().TextMuted) }
func badge(c *ui.Context, text string, good bool) {
	color := c.Theme().TextMuted
	if good {
		color = c.Theme().Success
	}
	statusBadge(c, text, color)
}
func statusBadge(c *ui.Context, text string, color ui.Color) {
	ui.Row(c).AlignItems(ui.Center).Shrink(0).Height(24).Padding(0, 9).Radius(12).Gap(6).Background(c.Theme().Surface.Mix(color, 0.13)).Children(func() {
		ui.Box(c).Size(6, 6).Radius(3).Background(color)
		ui.Text(c, text).SingleLine().FontSize(12).TextColor(color).FontWeight(600)
	})
}

// chip 是机器卡片和列表行里的小按钮，用来直接跳到相关操作。
func chip(c *ui.Context, key, label string, color ui.Color) ui.Element {
	t := c.Theme()
	b := ui.ButtonBase(c.Key(key)).Height(24).Padding(0, 9).Radius(12).Shrink(0).Center().Label(label).Background(t.Surface.Mix(color, .13))
	if b.Hovered() || b.FocusVisible() {
		b.Background(t.Surface.Mix(color, .24))
	}
	b.Children(func() { ui.Text(c, label).FontSize(12).FontWeight(600).TextColor(color).SingleLine() })
	return b
}

func iconTile(c *ui.Context, icon *ui.SVG, size float32, color ui.Color) ui.Element {
	return ui.Row(c).Size(size, size).Shrink(0).Radius(size * .28).Center().Background(c.Theme().Surface.Mix(color, .15)).Children(func() {
		ui.Icon(c, icon).Size(size*.52, size*.52).TextColor(color)
	})
}

// empty 是页面没有内容时的说明，actions 给出下一步。
func empty(c *ui.Context, icon *ui.SVG, heading, text string, actions func()) {
	card(c, func() {
		ui.Column(c).FillWidth().Padding(28, 12).Gap(10).AlignItems(ui.Center).Children(func() {
			iconTile(c, icon, 56, c.Theme().Accent)
			ui.Text(c, heading).FontSize(16).FontWeight(650).TextAlign(ui.Center)
			ui.Text(c, text).MaxWidth(480).FontSize(13).LineHeight(1.5).TextAlign(ui.Center).TextColor(c.Theme().TextMuted)
			if actions != nil {
				ui.Row(c).Gap(8).Padding(6, 0, 0, 0).Children(actions)
			}
		})
	})
}

func note(c *ui.Context, text string) {
	if text == "" {
		return
	}
	t := c.Theme()
	ui.Column(c).FillWidth().Padding(11, 14).Radius(9).Background(t.Surface.Mix(t.Warning, 0.13)).Children(func() {
		ui.Text(c, text).FontSize(13).Selectable()
	})
}
func line(c *ui.Context) { ui.Box(c).FillWidth().Height(1).Shrink(0).Background(c.Theme().Border) }
func (s *nativeApp) btn(c *ui.Context, key, label, kind string, fn func()) {
	var b ui.Element
	if kind == "primary" {
		b = ui.PrimaryButton(c.Key(key), label)
	} else {
		b = ui.Button(c.Key(key), label)
	}
	b.Padding(7, 12).Label(label).Disabled(s.busy)
	if s.compact {
		b.Padding(7, 8).FontSize(13)
	}
	switch kind {
	case "destroy":
		t := c.Theme()
		bg := t.Danger
		if b.Hovered() {
			bg = bg.Mix(t.Text, .15)
		}
		b.Background(bg).Border(1, bg).TextColor(t.AccentText)
	case "quiet", "danger":
		color := c.Theme().Text
		if kind == "danger" {
			color = c.Theme().Danger
		}
		b.BorderWidth(0).TextColor(color).Padding(6, 8)
		if !b.Hovered() {
			b.Background(ui.Color{})
		}
	}
	if b.Clicked() && !s.busy {
		fn()
	}
}
func (s *nativeApp) toggle(c *ui.Context, key, label, hint string, on, disabled bool, change func(bool)) {
	ui.Row(c).FillWidth().AlignItems(ui.Center).Gap(12).Children(func() {
		group(c, func() {
			body(c, label)
			if hint != "" {
				muted(c, hint)
			}
		})
		previous := on
		if ui.Switch(c.Key(key), &on).Label(label).Disabled(disabled || s.busy).Changed() && !disabled && !s.busy {
			change(!previous)
		}
	})
}
func (s *nativeApp) copy(c *ui.Context, key, label, value string) {
	s.btn(c, key, label, "quiet", func() {
		c.WriteClipboardThen(value, func(err error) {
			if err != nil {
				s.fail(err)
				return
			}
			s.toast(T("已复制"))
		})
	})
}
