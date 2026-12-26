package main

import (
	"github.com/egoist/mygo/ui"
)

func desktopTheme(dark bool) *ui.Theme {
	t := ui.LightTheme()
	t.Background = ui.Hex("#f4f6f6")
	t.Surface = ui.Hex("#ffffff")
	t.Text = ui.Hex("#142822")
	t.TextMuted = ui.Hex("#526661")
	t.Border = ui.Hex("#d7e1dd")
	t.Accent = ui.Hex("#087d5d")
	t.AccentHover = ui.Hex("#07694f")
	t.AccentPressed = ui.Hex("#05533e")
	t.Success = t.Accent
	if dark {
		t = ui.DarkTheme()
		t.Background = ui.Hex("#131917")
		t.Surface = ui.Hex("#1e2824")
		t.Border = ui.Hex("#35453e")
		t.Accent = ui.Hex("#0b805e")
		t.AccentHover = ui.Hex("#0a906b")
		t.AccentPressed = ui.Hex("#08674e")
		t.Success = ui.Hex("#6bd6ad")
	}
	t.FontSize = 14
	t.Radius = 8
	t.Focus = t.Success
	t.AccentText = ui.Hex("#ffffff")
	return t
}

func card(c *ui.Context, draw func()) {
	t := c.Theme()
	ui.Column(c).FillWidth().Shrink(0).Padding(16).Gap(10).Background(t.Surface).Radius(13).Border(1, t.Border).Children(draw)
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
	t := c.Theme()
	color := t.TextMuted
	if good {
		color = t.Success
	}
	ui.Row(c).AlignItems(ui.Center).Shrink(0).Padding(4, 9).Radius(12).Gap(6).Background(t.Surface.Mix(color, 0.10)).Children(func() {
		ui.Box(c).Size(6, 6).Radius(3).Background(color)
		ui.Text(c, text).SingleLine().FontSize(12).TextColor(color).FontWeight(550)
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
	case "quiet", "danger":
		color := c.Theme().Success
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
func (s *nativeApp) toggle(c *ui.Context, key, label string, on, disabled bool, change func(bool)) {
	item := ui.Row(c).AlignItems(ui.Center).Gap(10)
	item.FillWidth()
	item.Children(func() {
		ui.Text(c, label).Grow(1)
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
