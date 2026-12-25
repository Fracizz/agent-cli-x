package main

import (
	"image/png"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/egoist/mygo/ui"
)

func TestUpdateSignal(t *testing.T) {
	s, err := newUpdateSession()
	if err != nil {
		t.Fatal(err)
	}
	defer s.cleanup()
	if readSession("../unsafe") != "" || readSession("") != "" || readSession(s.token()) != s {
		t.Fatal("更新标识无效")
	}
	if s.stage() != installing {
		t.Fatal("初始阶段错误")
	}
	s.mark("restart")
	if s.stage() != restarting {
		t.Fatal("应等待新窗口")
	}
	s.mark("done")
	if s.stage() != finished {
		t.Fatal("未收到就绪通知")
	}
	s.cleanup()
	if _, err := os.Stat(string(s)); !os.IsNotExist(err) {
		t.Fatal("未清理临时目录")
	}
}

func TestNativeUpdateView(t *testing.T) {
	prev := useEnglish.Swap(false)
	defer useEnglish.Store(prev)
	logo, err := ui.DecodeBitmap(updateIcon)
	if err != nil {
		t.Fatal(err)
	}
	u := updateView{logo: logo, versions: "0.0.28  →  0.0.29"}
	tester := ui.NewTester(u.view, updateWidth, updateHeight)
	for _, dark := range []bool{false, true} {
		tester.SetDark(dark)
		tester.SetScale(2)
		for stage, title := range []string{"正在替换程序", "正在启动新版", "更新完成", "更新未完成"} {
			u.stage = updateStage(stage)
			tester.Frame()
			if dir := os.Getenv("DESKTOP_UPDATE_PREVIEW"); dir != "" {
				tester.Advance(600 * time.Millisecond)
				name := []string{"install", "restart", "done", "failure"}[stage]
				if dark {
					name += "-dark"
				}
				out, err := os.Create(filepath.Join(dir, updatePrefix+name+".png"))
				if err != nil {
					t.Fatal(err)
				}
				err = png.Encode(out, tester.Image())
				out.Close()
				if err != nil {
					t.Fatal(err)
				}
			}
			if !tester.HasText(title) || !tester.HasText(u.versions) || tester.HasText("关闭") != (u.stage == failed) {
				t.Fatal(tester.Texts())
			}
		}
	}
}
