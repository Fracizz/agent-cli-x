package main

import (
	_ "embed"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"time"

	"github.com/egoist/mygo"
	"github.com/egoist/mygo/ui"
)

// 仍然只分发一个程序。旧版在替换前用自身启动独立的原生窗口；窗口不拿单实例锁，
// 不操作程序文件，也不启动业务。新版主界面真正就绪后，才由它发出完成通知。
const (
	updatePrefix = "acx-update-"
	updateFlag   = "--update-window"
	restartFlag  = "--after-update"
	updateWidth  = 420
	updateHeight = 218
)

//go:embed resources/icon.png
var updateIcon []byte

type updateStage int

const (
	installing updateStage = iota
	restarting
	finished
	failed
)

// 三个进程只交换临时目录名。用空目录做一次性标记，不传路径、脚本或任意文件内容。
type updateSession string

func newUpdateSession() (updateSession, error) {
	dir, err := os.MkdirTemp("", updatePrefix)
	return updateSession(dir), err
}

func (s updateSession) token() string { return filepath.Base(string(s)) }

var sessionName = regexp.MustCompile("^" + updatePrefix + "[0-9]{1,20}$")

func readSession(token string) updateSession {
	if !sessionName.MatchString(token) {
		return ""
	}
	path := filepath.Join(os.TempDir(), token)
	if info, err := os.Lstat(path); err != nil || !info.IsDir() {
		return ""
	}
	return updateSession(path)
}

func (s updateSession) mark(name string) {
	if s != "" {
		_ = os.Mkdir(filepath.Join(string(s), name), 0700)
	}
}

func (s updateSession) has(name string) bool {
	info, err := os.Stat(filepath.Join(string(s), name))
	return err == nil && info.IsDir()
}

func (s updateSession) cleanup() {
	if s == "" {
		return
	}
	for _, name := range []string{"shown", "restart", "done", "failed"} {
		if s.has(name) {
			_ = os.Remove(filepath.Join(string(s), name))
		}
	}
	_ = os.Remove(string(s))
}

func (s updateSession) stage() updateStage {
	switch {
	case s.has("failed"):
		return failed
	case s.has("done"):
		return finished
	case s.has("restart"):
		return restarting
	default:
		return installing
	}
}

func showUpdateWindow(exe, versions string) (updateSession, error) {
	s, err := newUpdateSession()
	if err != nil {
		return "", err
	}
	cmd := exec.Command(exe, updateFlag, s.token(), versions)
	if err := cmd.Start(); err != nil {
		s.cleanup()
		return "", err
	}
	exited := make(chan struct{})
	go func() { _ = cmd.Wait(); close(exited) }()
	// 等首帧，避免旧窗口已经关闭而进度窗口尚未出现。
	timeout := time.NewTimer(10 * time.Second)
	defer timeout.Stop()
	tick := time.NewTicker(40 * time.Millisecond)
	defer tick.Stop()
	for {
		select {
		case <-tick.C:
			if s.has("shown") {
				return s, nil
			}
		case <-timeout.C:
			_ = cmd.Process.Kill()
			<-exited
			s.cleanup()
			return "", errf("更新窗口未能启动，请重试")
		case <-exited:
			s.cleanup()
			return "", errf("更新窗口未能启动，请重试")
		}
	}
}

func updateWindowMode() bool {
	if len(os.Args) != 4 || os.Args[1] != updateFlag {
		return false
	}
	s := readSession(os.Args[2])
	if s == "" {
		return true
	}
	defer s.cleanup()
	settings := loadSettings()
	mygo.App.SetLanguages("zh-Hans", "en")
	applyLanguage(settings.Language)
	applyTheme(settings.Theme)
	mygo.App.SetMenu(nil)
	mygo.App.WhenReady(func() {
		icon, _ := ui.DecodeBitmap(updateIcon)
		u := updateView{versions: os.Args[3], logo: icon}
		w := mygo.NewWindow(mygo.WindowOptions{
			Title: T("正在更新 agent-cli-x"), Width: updateWidth, Height: updateHeight,
			TitleBarStyle: mygo.TitleBarHidden, HideWindowButtons: true,
			DisableResize: true, DisableMaximize: true, DisableFullScreen: true,
			Content: ui.View(u.view),
		})
		_ = w.SetIcon(updateIcon)
		w.OnReadyToShow(func() { s.mark("shown") })
		w.OnClose(func(e *mygo.CloseEvent) {
			if u.stage == installing || u.stage == restarting {
				e.PreventDefault()
			}
		})
		go s.follow(w, &u)
	})
	if err := mygo.App.Run(); err != nil {
		fmt.Fprintln(os.Stderr, err)
	}
	return true
}

func (s updateSession) follow(w *mygo.Window, u *updateView) {
	deadline := time.Now().Add(2 * time.Minute)
	last := installing
	for {
		time.Sleep(100 * time.Millisecond)
		stage := s.stage()
		if stage != finished && time.Now().After(deadline) {
			stage = failed
		}
		if stage == last {
			continue
		}
		last = stage
		w.Update(func() { u.stage = stage })
		switch stage {
		case failed:
			return
		case finished:
			time.Sleep(1100 * time.Millisecond)
			mygo.App.Quit()
			return
		}
	}
}

type updateView struct {
	versions string
	logo     *ui.Bitmap
	stage    updateStage
}

func (u *updateView) view(c *ui.Context) {
	theme := *c.Theme()
	theme.Accent = ui.Hex("#0b7d4e")
	if theme.Dark {
		theme.Accent = ui.Hex("#34d389")
	}
	theme.InactiveAccent = theme.Accent
	ui.Themed(c, &theme).Fill().Children(func() { u.content(c) })
}

func (u *updateView) content(c *ui.Context) {
	t := c.Theme()
	title := []string{T("正在替换程序"), T("正在启动新版"), T("更新完成"), T("更新未完成")}[u.stage]
	ui.Column(c).Fill().Padding(26, 28, 22, 28).Gap(18).AlignItems(ui.Stretch).DragWindow().Children(func() {
		ui.Row(c).Gap(16).AlignItems(ui.Center).Children(func() {
			if u.logo != nil {
				ui.Image(c, u.logo).Size(48, 48)
			}
			ui.Column(c).Grow(1).Gap(5).Children(func() {
				ui.Text(c, title).FontSize(18).FontWeight(600).Role(ui.RoleStatus)
				ui.Text(c, u.versions).FontSize(13).TextColor(t.TextMuted)
			})
		})
		if u.stage == failed {
			ui.Text(c, T("未能确认新版就绪。请查看主窗口提示，或重新打开程序。")).FontSize(13).TextColor(t.Danger)
			ui.Row(c).Justify(ui.End).Children(func() {
				if ui.Button(c, T("关闭")).Clicked() {
					mygo.App.Quit()
				}
			})
			return
		}
		value := -1.0
		if u.stage == finished {
			value = 1
		}
		ui.Progress(c, value).Label(title)
		ui.Column(c).Gap(8).Children(func() {
			for i, name := range []string{T("校验并替换文件"), T("重新打开 agent-cli-x")} {
				done, active := i < int(u.stage), i == int(u.stage)
				color := t.TextMuted
				if active || done {
					color = t.Text
				}
				ui.Row(c.Key(name)).Gap(10).AlignItems(ui.Center).Children(func() {
					ui.Box(c).Size(16, 16).Draw(func(p *ui.Painter, r ui.Rect) {
						ring := (&ui.Path{}).Circle(r.X+8, r.Y+8, 6.5)
						switch {
						case done:
							p.FillPath(ring, t.Accent)
							p.StrokePath((&ui.Path{}).MoveTo(r.X+4.5, r.Y+8).LineTo(r.X+7, r.Y+10.5).LineTo(r.X+11.5, r.Y+5.5), 1.6, t.Background)
						case active:
							p.StrokePath(ring, 1.5, t.Accent)
							p.FillPath((&ui.Path{}).Circle(r.X+8, r.Y+8, 3), t.Accent)
						default:
							p.StrokePath(ring, 1.3, t.Border)
						}
					})
					ui.Text(c, name).FontSize(13).TextColor(color)
				})
			}
		})
	})
}
