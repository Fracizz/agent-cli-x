// agent-cli-x 桌面版：免安装的单个 exe，内嵌同版本 CLI。业务都由 CLI 完成，
// 这里只负责界面、托盘、通知和首次设置。
package main

import (
	"context"
	_ "embed"
	"encoding/json"
	"github.com/egoist/mygo/ui"
	"log"
	"os"
	"slices"
	"strings"
	"sync"
	"time"

	"github.com/egoist/mygo"
	_ "github.com/egoist/mygo/locales/zh-Hans" // MyGo 自带文字（对话框按钮等）的中文
)

//go:embed resources/tray.png
var trayIcon []byte

// 版本号以 mygo.json 为准，go run 和 mygo build 得到的一致。
//
//go:embed mygo.json
var appConfig []byte

func appVersion() string {
	var c struct {
		Version string `json:"version"`
	}
	if err := json.Unmarshal(appConfig, &c); err != nil {
		log.Fatal(err)
	}
	return c.Version
}

// loginArg 标记随系统登录启动：只进托盘，不打开窗口。
const loginArg = "--from-login"

type shell struct {
	desk *Desk
	mu   sync.Mutex
	win  *mygo.Window
	view *nativeApp
}

// open 打开或唤起主窗口，page 非空时切到对应页面。
func (s *shell) open(page string) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.win != nil {
		s.win.Restore()
		s.win.Show()
		s.win.Focus()
		if page != "" {
			v := s.view
			s.win.Update(func() { v.navigate(page) })
		}
		return
	}
	ctx, cancel := context.WithCancel(context.Background())
	v := &nativeApp{ctx: ctx, d: s.desk, page: "machines"}
	s.view = v
	w := mygo.NewWindow(mygo.WindowOptions{
		Title: "agent-cli-x", Content: ui.View(v.view),
		Width: 1120, Height: 740, MinWidth: 860, MinHeight: 560,
		StateKey:        "main",
		BackgroundColor: "light-dark(#eef5fd, #0f1a28)",
	})
	s.win = w
	v.post = func(fn func()) {
		if ctx.Err() == nil {
			w.Update(func() {
				if ctx.Err() == nil {
					fn()
				}
			})
		}
	}
	v.ctx = context.WithValue(ctx, windowContextKey{}, w)
	_ = w.SetIcon(updateIcon)
	w.OnFocus(func() {
		if v.ready {
			v.offerClipboard()
		}
	})
	if len(os.Args) == 3 && os.Args[1] == restartFlag {
		session := readSession(os.Args[2])
		var once sync.Once
		w.OnReadyToShow(func() {
			once.Do(func() {
				s.desk.mu.Lock()
				startupFailed := s.desk.startupErr != ""
				s.desk.mu.Unlock()
				if startupFailed {
					session.mark("failed")
					return
				}
				session.mark("done")
			})
		})
		w.OnClosed(func() { once.Do(func() { session.mark("failed") }) })
	}
	v.start(page)
	go func() {
		poll := time.NewTicker(15 * time.Second)
		defer poll.Stop()
		daily := time.NewTicker(24 * time.Hour)
		defer daily.Stop()
		for tick := 1; ; tick++ {
			select {
			case <-ctx.Done():
				return
			case <-poll.C:
				full := tick%20 == 0
				v.post(func() {
					if v.busy || !v.ready {
						return
					}
					if full || v.page == "hub" {
						v.reload()
					} else if v.page == "machines" {
						v.readMachines()
					}
					if v.page == "access" {
						v.loadAccess()
					}
				})
			case <-daily.C:
				v.autoUpdate()
			}
		}
	}()
	w.OnClosed(func() {
		cancel()
		v.leaveHistory()
		v.closeDialog()
		s.mu.Lock()
		if s.win == w {
			s.win = nil
			s.view = nil
		}
		s.mu.Unlock()
		s.trayHint()
	})
	s.desk.monitor.Wake()
}

func (s *shell) window() *mygo.Window {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.win
}

// trayHint 在第一次关闭窗口时说明应用仍在托盘。
func (s *shell) trayHint() {
	d := s.desk
	d.mu.Lock()
	shown := d.settings.TrayHint
	d.settings.TrayHint = true
	saved := d.settings
	d.mu.Unlock()
	if shown {
		return
	}
	if err := saveSettings(saved); err != nil {
		log.Printf("保存设置失败：%s", err)
	}
	go d.notify("tray-hint", T("agent-cli-x 仍在后台运行"), T("继续关注机器状态。点托盘图标可重新打开，右键可退出。"))
}

func (s *shell) trayMenu() *mygo.Menu {
	return mygo.NewMenu([]*mygo.MenuItem{
		{Label: T("打开 agent-cli-x"), Click: func(*mygo.MenuItem, *mygo.Window) { s.open("") }},
		{Label: T("邀请别人访问本机…"), Click: func(*mygo.MenuItem, *mygo.Window) { s.open("invite") }},
		mygo.Separator(),
		{Label: T("退出"), Click: func(*mygo.MenuItem, *mygo.Window) { mygo.App.Quit() }},
	})
}

func main() {
	if updateWindowMode() {
		return
	}
	login := mygo.App.WasOpenedAtLogin()
	if login {
		os.Args = append(os.Args, loginArg)
	}
	if !mygo.App.RequestSingleInstanceLock() {
		return
	}
	exe, err := os.Executable()
	if err != nil {
		log.Fatal(err)
	}
	removeOld(exe)

	cli := &CLI{}
	desk := &Desk{cli: cli, monitor: newMonitor(cli), updater: newUpdater(appVersion(), exe), settings: loadSettings(), languageChanged: func() {}}
	// 尽早确定语言，后面的报错和托盘才会用对
	mygo.App.SetLanguages("zh-Hans", "en")
	applyLanguage(desk.settings.Language)
	if err := cli.ensureInstalled(); err != nil {
		log.Printf("准备 agent-cli-x 失败：%s", err)
		desk.startupErr = err.Error()
	}
	s := &shell{desk: desk}
	desk.monitor.notify = desk.notify
	desk.monitor.visible = func() bool { return s.window() != nil }
	desk.monitor.changed = func(m Machine) {
		s.mu.Lock()
		v := s.view
		s.mu.Unlock()
		if v != nil {
			v.post(func() {
				for i := range v.machines {
					if v.machines[i].Name == m.Name {
						v.machines[i] = m
						return
					}
				}
			})
		}
	}
	mygo.App.SetMenu(nil)
	mygo.App.OnWindowAllClosed(func() {}) // 关闭窗口后留在托盘
	applyTheme(desk.settings.Theme)

	mygo.App.OnSecondInstance(func(args []string, _ string) {
		if !slices.Contains(args, loginArg) {
			mygo.App.WhenReady(func() { s.open("") })
		}
	})
	mygo.App.OnNotificationClick(func(id string) {
		page := "machines"
		if strings.HasPrefix(id, "job-") {
			page = "jobs"
		}
		s.open(page)
	})
	ctx, cancel := context.WithCancel(context.Background())
	mygo.App.OnQuit(cancel)
	mygo.App.WhenReady(func() {
		// 免安装版可能被移动过，已开启登录启动时把路径更新到当前位置
		if mygo.App.IsPackaged() && mygo.App.OpenAtLogin() {
			if err := mygo.App.SetOpenAtLogin(true); err != nil {
				log.Printf("更新登录启动项失败：%s", err)
			}
		}
		tray, err := mygo.NewTray(mygo.TrayOptions{
			ID: "main", Icon: trayIcon, ToolTip: "agent-cli-x",
			Menu: s.trayMenu(),
		})
		if err != nil {
			log.Printf("创建托盘图标失败：%s", err)
		} else {
			tray.OnClick(func() { s.open("") })
			desk.languageChanged = func() { tray.SetMenu(s.trayMenu()) }
		}
		if !login || err != nil {
			s.open("")
		}
		go desk.monitor.Run(ctx)
	})
	if err := mygo.App.Run(); err != nil {
		log.Fatal(err)
	}
}
