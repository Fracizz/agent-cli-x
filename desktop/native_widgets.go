package main

import (
	"github.com/egoist/mygo/ui"
)

// 主色是图标里的石墨色，绿色只表示“在线、正常”，避免和按钮混淆。
func desktopTheme(dark bool) *ui.Theme {
	t := ui.LightTheme()
	t.Background = ui.Hex("#f6f6f5")
	t.Surface = ui.Hex("#ffffff")
	t.SurfaceHover = ui.Hex("#f0f0ee")
	t.SurfacePressed = ui.Hex("#e7e7e4")
	t.Border = ui.Hex("#e0e0dd")
	t.Text = ui.Hex("#1c1f1e")
	t.TextMuted = ui.Hex("#626664")
	t.Accent = ui.Hex("#262b29")
	t.AccentHover = ui.Hex("#3a403d")
	t.AccentPressed = ui.Hex("#111413")
	t.AccentText = ui.Hex("#ffffff")
	t.Success = ui.Hex("#12805a")
	t.Warning = ui.Hex("#b26a00")
	t.Danger = ui.Hex("#c43d32")
	if dark {
		t = ui.DarkTheme()
		t.Background = ui.Hex("#161817")
		t.Surface = ui.Hex("#1f2221")
		t.SurfaceHover = ui.Hex("#292d2b")
		t.SurfacePressed = ui.Hex("#313634")
		t.Border = ui.Hex("#343836")
		t.Text = ui.Hex("#ecedeb")
		t.TextMuted = ui.Hex("#a0a5a2")
		t.Accent = ui.Hex("#e9ebe9")
		t.AccentHover = ui.Hex("#ffffff")
		t.AccentPressed = ui.Hex("#cfd3d0")
		t.AccentText = ui.Hex("#161817")
		t.Success = ui.Hex("#3fc48a")
		t.Warning = ui.Hex("#e5a53d")
		t.Danger = ui.Hex("#ee7a6f")
	}
	t.InactiveAccent = t.Accent
	t.FontSize = 14
	t.Radius = 8
	t.Focus = t.Success
	return t
}

// 侧栏在浅色和深色模式下都用深色。
func sidebarTheme(dark bool) *ui.Theme {
	t := desktopTheme(true)
	t.Background, t.Border = ui.Hex("#222725"), ui.Hex("#222725")
	t.SurfaceHover = ui.Hex("#2d3330")
	if dark {
		t.Background, t.Border = ui.Hex("#101211"), ui.Hex("#2a2e2c")
		t.SurfaceHover = ui.Hex("#1d201f")
	}
	return t
}

// 开关的滑块固定是白色，打开时用绿色，深色模式下才看得清。
func switchTheme(dark bool) *ui.Theme {
	t := desktopTheme(dark)
	t.Accent = ui.Hex("#12805a")
	if dark {
		t.Accent = ui.Hex("#2a9d6b")
	}
	t.InactiveAccent = t.Accent
	return t
}

const monoFont = "Cascadia Mono, Consolas"

func card(c *ui.Context, draw func()) {
	t := c.Theme()
	ui.Column(c).FillWidth().Shrink(0).Padding(16).Gap(10).Background(t.Surface).Radius(10).Border(1, t.Border).Children(draw)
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
	ui.Row(c).AlignItems(ui.Center).Shrink(0).Padding(3, 8).Radius(6).Gap(6).Background(c.Theme().Surface.Mix(color, 0.10)).Children(func() {
		ui.Box(c).Size(6, 6).Radius(3).Background(color)
		ui.Text(c, text).SingleLine().FontSize(12).TextColor(color).FontWeight(550)
	})
}

// chip 是列表行里的小按钮，用来直接跳到相关操作。
func chip(c *ui.Context, key, label string) ui.Element {
	t := c.Theme()
	b := ui.ButtonBase(c.Key(key)).Padding(3, 8).Radius(6).Shrink(0).Label(label).Background(t.Surface.Mix(t.Text, .08))
	if b.Hovered() || b.FocusVisible() {
		b.Background(t.Surface.Mix(t.Text, .16))
	}
	b.Children(func() { ui.Text(c, label).FontSize(12).FontWeight(550).SingleLine() })
	return b
}

func iconTile(c *ui.Context, icon *ui.SVG, size float32) {
	t := c.Theme()
	ui.Row(c).Size(size, size).Shrink(0).Radius(8).Center().Background(t.Surface.Mix(t.TextMuted, .10)).Children(func() {
		ui.Icon(c, icon).Size(size*.53, size*.53).TextColor(t.TextMuted)
	})
}

// empty 是页面没有内容时的说明，actions 给出下一步。
func empty(c *ui.Context, icon *ui.SVG, heading, text string, actions func()) {
	card(c, func() {
		ui.Column(c).FillWidth().Padding(28, 12).Gap(10).AlignItems(ui.Center).Children(func() {
			iconTile(c, icon, 48)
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
		theme := daySwitch
		if c.Theme().Dark {
			theme = nightSwitch
		}
		ui.Themed(c, theme).Shrink(0).Children(func() {
			if ui.Switch(c.Key(key), &on).Label(label).Disabled(disabled || s.busy).Changed() && !disabled && !s.busy {
				change(!previous)
			}
		})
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
