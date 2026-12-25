// agent-cli-x 桌面版：免安装的单个 exe，内嵌同版本 CLI。业务都由 CLI 完成，
// 这里只负责界面、托盘、通知和首次设置。
package main

import (
	"context"
	"embed"
	"encoding/json"
	"io/fs"
	"log"
	"os"
	"slices"
	"strings"
	"sync"

	"github.com/egoist/mygo"
	_ "github.com/egoist/mygo/locales/zh-Hans" // MyGo 自带文字（对话框按钮等）的中文
)

//go:embed resources/tray.png
var trayIcon []byte

// 前端是无需构建的静态页面。
//
//go:embed all:frontend
var frontend embed.FS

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
			_ = navigate.Emit(s.win, page)
		}
		return
	}
	w := mygo.NewWindow(mygo.WindowOptions{
		Title: "agent-cli-x", URL: "/#" + page,
		Width: 1120, Height: 740, MinWidth: 860, MinHeight: 560,
		StateKey: "main", TitleBarStyle: mygo.TitleBarHidden, TitleBarHeight: 34,
		BackgroundColor: "light-dark(#f4f5f4, #131514)",
	})
	s.win = w
	if len(os.Args) == 3 && os.Args[1] == restartFlag {
		session := readSession(os.Args[2])
		var once sync.Once
		w.Page().OnDidFinishLoad(func() {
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
		w.Page().OnDidFailLoad(func(*mygo.LoadError) { once.Do(func() { session.mark("failed") }) })
	}
	w.Page().OnContextMenu(editMenu)
	w.OnClosed(func() {
		s.mu.Lock()
		if s.win == w {
			s.win = nil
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

// editMenu 把 WebView 的右键菜单精简为编辑项。页面只在输入框和选中文字上放行系统菜单，
// 其余位置显示自己的菜单（见 app.js）。
func editMenu(e *mygo.ContextMenuEvent) {
	if !e.Editable && e.SelectionText == "" {
		e.PreventDefault()
		return
	}
	labels := []struct{ id, text string }{
		{mygo.ContextMenuUndo, T("撤销")}, {mygo.ContextMenuRedo, T("重做")}, {},
		{mygo.ContextMenuCut, T("剪切")}, {mygo.ContextMenuCopy, T("复制")}, {mygo.ContextMenuPaste, T("粘贴")}, {},
		{mygo.ContextMenuSelectAll, T("全选")},
	}
	var items []*mygo.MenuItem
	split := false
	for _, l := range labels {
		if l.id == "" {
			split = len(items) > 0
			continue
		}
		item := e.Menu.ItemByID(l.id)
		if item == nil || item.Hidden {
			continue
		}
		if split {
			items, split = append(items, mygo.Separator()), false
		}
		item.Label = l.text
		items = append(items, item)
	}
	if len(items) == 0 {
		e.PreventDefault()
		return
	}
	e.Menu = mygo.NewMenu(items)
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
		if w := s.window(); w != nil {
			_ = machineChanged.Emit(w, m)
		}
	}

	web, err := fs.Sub(frontend, "frontend")
	if err != nil {
		log.Fatal(err)
	}
	mygo.SetFrontend(web)
	mygo.App.SetMenu(nil)
	mygo.App.OnWindowAllClosed(func() {}) // 关闭窗口后留在托盘
	applyTheme(desk.settings.Theme)
	mygo.Bind(desk)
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
