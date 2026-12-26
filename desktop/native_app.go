package main

import (
	"context"
	"fmt"
	"strings"
	"time"

	"github.com/egoist/mygo/ui"
)

// All view state lives on the main thread. Workers capture arguments before
// starting and publish their results via Window.Update while the window lives.
type nativeApp struct {
	ctx                        context.Context
	d                          *Desk
	post                       func(func())
	overview                   Overview
	machines                   []Machine
	relations                  RelationMap
	pair                       pairingState
	devices                    deviceState
	history                    historyState
	hub                        HubState
	health                     []map[string]any
	healthErr, skillsErr, boot string
	skills                     []Skill
	progress                   Progress
	update                     string
	page                       string
	ready, busy, compact       bool
	modal                      *nativeDialog
	onDismiss                  func()
	serial                     int
	notice                     string
	until                      time.Time
	revision, inventory        uint64
}
type nativeDialog struct {
	heading string
	draw    func(*ui.Context)
	problem string
}

func asMap(v any) map[string]any { m, _ := v.(map[string]any); return m }
func str(v any) string {
	if v == nil {
		return ""
	}
	return fmt.Sprint(v)
}
func array(v any) []any { a, _ := v.([]any); return a }
func (s *nativeApp) start(page string) {
	report := func(p Progress) { s.post(func() { s.progress = p }) }
	s.ctx = context.WithValue(s.ctx, progressContextKey{}, report)
	go func() {
		o := s.d.Overview(s.ctx)
		s.post(func() {
			s.overview = o
			s.ready = true
			s.navigate(page)
			if !o.Initialized && o.CLIPath != "" && !o.Settings.SkipSetup && s.modal == nil {
				s.welcome(nil)
			}
			s.reload()
		})
	}()
	go s.autoUpdate()
}
func (s *nativeApp) autoUpdate() {
	if version, err := s.d.CheckUpdate(s.ctx); err == nil {
		s.post(func() { s.update = version })
	}
}
func (s *nativeApp) readMachines() {
	s.inventory++
	n := s.inventory
	go func() {
		list, err := s.d.Machines(s.ctx)
		s.post(func() {
			if n != s.inventory {
				return
			}
			if err != nil {
				s.fail(err)
				return
			}
			first := s.machines == nil
			s.machines = list
			if first {
				s.offerClipboard()
			}
		})
		rel, err := s.d.Relations(s.ctx)
		if err == nil {
			s.post(func() {
				if n == s.inventory {
					s.relations = rel
				}
			})
		}
	}()
}
func (s *nativeApp) reload() {
	s.revision++
	n, page := s.revision, s.page
	commit := func(fn func()) {
		s.post(func() {
			if n == s.revision {
				fn()
			}
		})
	}
	s.readMachines()
	go func() {
		o := s.d.Overview(s.ctx)
		commit(func() {
			s.overview = o
			if page == "access" && s.page == page {
				s.loadAccess()
			}
		})
		if !o.Initialized {
			commit(func() { s.health = nil; s.healthErr = "" })
			return
		}
		v, err := s.d.Health(s.ctx)
		var checks []map[string]any
		for _, check := range array(asMap(v)["checks"]) {
			checks = append(checks, asMap(check))
		}
		commit(func() {
			s.health = checks
			s.healthErr = ""
			if err != nil {
				s.healthErr = err.Error()
			}
		})
	}()
	if page == "hub" {
		go func() { h := s.d.Hub(s.ctx); commit(func() { s.hub = h }) }()
	}
	if page == "settings" || !s.overview.Initialized {
		go func() {
			list, err := s.d.Skills(s.ctx)
			commit(func() {
				s.skills = list
				s.skillsErr = ""
				if err != nil {
					s.skillsErr = err.Error()
				}
			})
		}()
		if page == "settings" {
			go func() {
				b, err := s.d.BootStatus(s.ctx)
				if err != nil {
					b = "unknown"
				}
				commit(func() { s.boot = b })
			}()
		}
	}
}
func (s *nativeApp) navigate(page string) {
	if !s.ready {
		return
	}
	switch page {
	case "invite":
		s.inviteDialog("", nil)
	case "add":
		s.addDialog(nil, "")
	case "":
		return
	default:
		s.goPage(page)
	}
}
func (s *nativeApp) goPage(page string) {
	if s.busy {
		return
	}
	s.closeDialog()
	if s.page == "jobs" || s.page == "activity" {
		s.leaveHistory()
	}
	s.page = page
	s.notice = ""
	switch page {
	case "jobs", "activity":
		s.loadHistory()
	case "access":
		s.loadAccess()
	case "hub", "health", "settings":
		s.reload()
	}
}
func (s *nativeApp) run(work func() error, done func()) {
	if s.busy {
		return
	}
	s.busy = true
	if s.modal != nil {
		s.modal.problem = ""
	}
	go func() {
		err := work()
		s.post(func() {
			s.busy = false
			if err != nil {
				s.fail(err)
				return
			}
			if done != nil {
				done()
			}
		})
	}()
}
func (s *nativeApp) toast(msg string) { s.notice = msg; s.until = time.Now().Add(5 * time.Second) }
func (s *nativeApp) fail(err error) {
	if err == nil {
		return
	}
	if s.modal != nil {
		s.modal.problem = err.Error()
	} else {
		s.toast(err.Error())
	}
}
func (s *nativeApp) closeDialog() {
	s.modal = nil
	if fn := s.onDismiss; fn != nil {
		s.onDismiss = nil
		fn()
	}
}
func (s *nativeApp) dialog(heading string, draw func(*ui.Context)) {
	s.closeDialog()
	s.serial++
	s.modal = &nativeDialog{heading: heading, draw: draw}
}
func (s *nativeApp) confirm(heading, description, submit string, danger bool, fn func()) {
	s.dialog(heading, func(c *ui.Context) {
		ui.Text(c, description).Selectable()
		row(c, func() {
			spacer(c)
			s.btn(c, "back", T("取消"), "", s.closeDialog)
			kind := "primary"
			if danger {
				kind = "destroy"
			}
			s.btn(c, "confirm", submit, kind, func() { s.closeDialog(); fn() })
		})
	})
}
func (s *nativeApp) reveal(heading, description, value string) {
	s.dialog(heading, func(c *ui.Context) {
		muted(c, description)
		ui.Text(c, value).Padding(12).Background(c.Theme().Background).Radius(10).Font(monoFont).FontSize(13).Selectable()
		row(c, func() { spacer(c); s.copy(c, "copy-secret", T("复制"), value) })
	})
}
func (s *nativeApp) field(c *ui.Context, key, label, placeholder string, value *string, secret bool) {
	ui.Column(c).FillWidth().Gap(6).Children(func() {
		if label != "" {
			body(c, label)
		}
		input := ui.TextInput(c.Key(key), value).Height(36).FillWidth().Label(label).Placeholder(placeholder).Disabled(s.busy)
		if secret {
			input.Password()
		}
	})
}
func (s *nativeApp) drawDialog(c *ui.Context) {
	m := s.modal
	if m == nil {
		return
	}
	open := true
	_, h := c.Size()
	modal := ui.Modal(c.Key(s.serial), &open, func() {
		ui.Row(c).Width(512).AlignItems(ui.Center).Gap(10).Children(func() {
			ui.Text(c, m.heading).FontSize(18).Bold().Grow(1).MinWidth(0).SingleLine()
			if s.busy {
				muted(c, T("处理中…"))
			}
			s.btn(c, "dismiss", T("关闭"), "quiet", s.closeDialog)
		})
		if m.problem != "" {
			ui.Text(c, m.problem).Width(512).TextColor(c.Theme().Danger).MaxLines(4).Selectable()
		}
		ui.Scroll(c.Key(s.serial)).Width(512).MaxHeight(h-238).Gap(12).Padding(3, 9, 4, 3).Children(func() { m.draw(c) })
	})
	modal.Background(c.Theme().Surface).Radius(16)
	if !open && s.modal == m && !s.busy {
		s.closeDialog()
	}
}
func (s *nativeApp) palette() {
	var q string
	s.dialog(T("快速跳转"), func(c *ui.Context) {
		enter := ui.TextInput(c.Key("palette"), &q).Placeholder(T("搜索机器或操作")).FillWidth().AutoFocus().Submitted()
		query := strings.ToLower(strings.TrimSpace(q))
		action := func(id, label string, fn func()) {
			if !strings.Contains(strings.ToLower(label), query) {
				return
			}
			act := func() { s.closeDialog(); fn() }
			if enter {
				enter = false
				act()
			}
			s.btn(c, "jump-"+id, label, "quiet", act)
		}
		for _, m := range s.machines {
			action("pc-"+m.Name, m.Name, func() { s.machineDrawer(m.Name) })
		}
		for _, p := range navPages() {
			action(p.id, p.label, func() { s.goPage(p.id) })
		}
		action("add", T("添加机器"), func() { s.addDialog(nil, "") })
		action("invite", T("邀请访问本机"), func() { s.inviteDialog("", nil) })
	})
}
