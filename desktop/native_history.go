package main

import (
	"bufio"
	"context"
	"errors"
	"fmt"
	"io"
	"regexp"
	"slices"
	"strings"
	"sync"
	"time"
	"unicode/utf8"

	"github.com/egoist/mygo/ui"
)

const (
	historyMaxLines  = 5000
	historyMaxBytes  = 256 << 10
	historyLineRunes = 2000
)

type historyStderr struct{ strings.Builder }

func (b *historyStderr) Write(p []byte) (int, error) {
	n := min(len(p), (16<<10)-b.Len())
	_, _ = b.Builder.Write(p[:n])
	return len(p), nil
}

// Keep one display line per physical line. Drain overlong lines in chunks,
// counting the discarded bytes without ever buffering the complete line.
func streamJobLines(ctx context.Context, r *bufio.Reader, emit func(string, int)) error {
	for {
		if err := ctx.Err(); err != nil {
			return err
		}
		part, more, err := r.ReadLine()
		if errors.Is(err, io.EOF) {
			return nil
		}
		if err != nil {
			return err
		}
		end := 0
		for n := 0; n < historyLineRunes && end < len(part); n++ {
			_, size := utf8.DecodeRune(part[end:])
			end += size
		}
		text := strings.ToValidUTF8(string(part[:end]), "�")
		cut := len(part) - end
		for more {
			if err := ctx.Err(); err != nil {
				return err
			}
			part, more, err = r.ReadLine()
			if errors.Is(err, io.EOF) {
				break
			}
			if err != nil {
				return err
			}
			cut += len(part)
		}
		emit(text, cut)
	}
}

type historyLog struct {
	lines                []string
	clipped              []bool
	size                 int
	lostLines, lostBytes int64
}

func (b *historyLog) add(text string, omitted int) {
	b.lostBytes += int64(omitted)
	if omitted > 0 {
		text += "…"
	}
	b.lines = append(b.lines, text)
	b.clipped = append(b.clipped, omitted > 0)
	b.size += len(text) + 1
	for len(b.lines) > historyMaxLines || b.size > historyMaxBytes {
		n := len(b.lines[0]) + 1
		b.size -= n
		b.lostLines++
		b.lostBytes += int64(n)
		if b.clipped[0] {
			b.lostBytes -= int64(len("…")) // The ellipsis was not in the stream.
		}
		b.clipped = b.clipped[1:]
		b.lines[0] = ""
		b.lines = b.lines[1:]
	}
}

type historyState struct {
	jobs                               JobList
	activity                           []Activity
	loaded, loading                    bool
	jobFilter, actFilter               int
	selected                           Job
	log                                historyLog
	logError                           string
	following                          bool
	taskList, outputList, activityList ui.ListState
	loadCancel, logCancel              context.CancelFunc
	timer                              *time.Timer
	generation, stream                 uint64
}

func (s *nativeApp) leaveHistory() {
	h := &s.history
	h.generation++
	if h.timer != nil {
		h.timer.Stop()
		h.timer = nil
	}
	if h.loadCancel != nil {
		h.loadCancel()
		h.loadCancel = nil
	}
	h.loading, h.loaded = false, false
	h.endLog()
}

func (h *historyState) endLog() {
	h.stream++
	if h.logCancel != nil {
		h.logCancel()
		h.logCancel = nil
	}
	h.following = false
}

func (s *nativeApp) loadHistory() {
	page := s.page
	if page != "jobs" && page != "activity" {
		return
	}
	h := &s.history
	if h.timer != nil {
		h.timer.Stop()
		h.timer = nil
	}
	if h.loadCancel != nil {
		h.loadCancel()
	}
	ctx, cancel := context.WithCancel(s.ctx)
	h.loadCancel = cancel
	h.generation++
	generation := h.generation
	h.loading = true
	go func() {
		var jobs JobList
		var events []Activity
		var err error
		if page == "jobs" {
			jobs = s.d.Jobs(ctx)
		} else {
			events, err = s.d.Activity()
		}
		s.post(func() {
			if h.generation != generation || s.page != page {
				return
			}
			cancel()
			h.loading, h.loaded = false, true
			h.loadCancel = nil
			if err != nil {
				s.fail(err)
				return
			}
			if page == "activity" {
				h.activity = events
				return
			}
			h.jobs = jobs
			if h.selected.ID != "" {
				found := false
				for _, j := range jobs.Jobs {
					if sameTask(j, h.selected) {
						found = true
						if h.logCancel == nil || j.Status != h.selected.Status {
							s.followTask(j)
						} else {
							h.selected = j
						}
						break
					}
				}
				if !found && !slices.Contains(jobs.Failed, h.selected.Peer) {
					h.endLog()
					h.selected = Job{}
					h.log = historyLog{}
				}
			}
			h.timer = time.AfterFunc(10*time.Second, func() {
				s.post(func() {
					if s.page == "jobs" && h.generation == generation {
						s.loadHistory()
					}
				})
			})
		})
	}()
}

func sameTask(a, b Job) bool { return a.Peer == b.Peer && a.ID == b.ID }

func (s *nativeApp) followTask(j Job) {
	h := &s.history
	h.endLog()
	h.selected, h.log, h.logError, h.following = j, historyLog{}, "", true
	h.outputList = ui.ListState{FollowEnd: true}
	ctx, cancel := context.WithCancel(s.ctx)
	h.logCancel = cancel
	stream := h.stream
	// Coalesce bursts before posting. A stalled UI can hold only one
	// notification, and a late callback cannot update a newer selection.
	go func() {
		defer cancel()
		var mu sync.Mutex
		var output historyLog
		pending := false
		flush := func() {
			if h.stream != stream {
				return
			}
			mu.Lock()
			h.log = output
			h.log.lines = slices.Clone(output.lines)
			h.log.clipped = nil // Used only by the writer when evicting rows.
			pending = false
			mu.Unlock()
		}
		err := s.d.JobLog(ctx, j.Peer, j.ID, func(text string, omitted int) {
			mu.Lock()
			output.add(text, omitted)
			if !pending {
				pending = true
				time.AfterFunc(50*time.Millisecond, func() { s.post(flush) })
			}
			mu.Unlock()
		})
		s.post(func() {
			if h.stream != stream {
				return
			}
			flush()
			h.following = false
			if err != nil {
				h.logError = err.Error()
				return
			}
			if j.Status == "running" {
				s.loadHistory()
			}
		})
	}()
}

func (s *nativeApp) historyActions(c *ui.Context) {
	if s.history.loading && s.history.loaded {
		muted(c, T("正在读取…"))
	}
	s.btn(c, "refresh-history", T("刷新"), "", s.loadHistory)
}

func (s *nativeApp) historyPage(c *ui.Context) {
	if s.page == "activity" {
		s.activityPage(c)
		return
	}
	h := &s.history
	running := 0
	jobs := make([]Job, 0, len(h.jobs.Jobs))
	for _, j := range h.jobs.Jobs {
		if j.Status == "running" {
			running++
		}
		if h.jobFilter == 1 && j.Status != "running" || h.jobFilter == 2 && !jobFailed(j) {
			continue
		}
		jobs = append(jobs, j)
	}
	row(c, func() {
		ui.Segmented(c.Key("jobs-filter"), &h.jobFilter, T("全部"), T("运行中"), T("失败")).Label(T("按状态筛选"))
		spacer(c)
		if running > 0 {
			statusBadge(c, T("%d 个正在运行", running), c.Theme().Accent)
		} else if h.loaded {
			muted(c, T("没有正在运行的任务"))
		}
		s.historyActions(c)
	})
	if len(h.jobs.Failed) > 0 {
		note(c, T("%s 查询失败", strings.Join(h.jobs.Failed, ", ")))
	}
	if h.loading && !h.loaded {
		muted(c, T("正在读取…"))
		return
	}
	if len(h.jobs.Jobs) == 0 && h.selected.ID == "" {
		empty(c, pageIcons["jobs"], T("没有任务"), T("让 AI 助手把构建、测试等耗时命令放到后台执行，进度和结果会出现在这里。"), nil)
		return
	}
	_, height := c.Size()
	listHeight := max(float32(260), height-228)
	ui.Row(c).FillWidth().AlignItems(ui.Start).Gap(16).Children(func() {
		width := float32(340)
		if s.compact {
			width = 260
		}
		ui.Column(c).Width(width).Shrink(0).Children(func() {
			if len(jobs) == 0 {
				card(c, func() { muted(c, T("没有符合条件的任务")) })
				return
			}
			h.taskList.Key = func(i int) any { return [2]string{jobs[i].Peer, jobs[i].ID} }
			ui.List(c.Key("job-list"), &h.taskList, len(jobs), func(i int) {
				s.taskRow(c, jobs[i])
			}).FillWidth().Height(listHeight).Gap(10)
		})
		ui.Column(c).Grow(1).MinWidth(0).Children(func() {
			card(c, func() {
				if h.selected.ID == "" {
					title(c, T("选择一个任务"))
					muted(c, T("实时查看它的输出。"))
					return
				}
				s.taskOutput(c, listHeight-36)
			})
		})
	})
}

func jobFailed(j Job) bool {
	return j.Status == "lost" || (j.Status != "running" && j.Status != "killed" && (j.Code == nil || *j.Code != 0))
}

func historyStatus(j Job) string {
	switch j.Status {
	case "running":
		return T("运行中")
	case "killed":
		return T("已终止")
	case "lost":
		return T("已消失")
	}
	if j.Code == nil {
		return T("失败")
	}
	if *j.Code == 0 {
		return T("完成")
	}
	return T("失败 %d", *j.Code)
}

func historyColor(t *ui.Theme, j Job) ui.Color {
	switch {
	case j.Status == "running":
		return t.Accent
	case jobFailed(j):
		return t.Danger
	case j.Status != "killed":
		return t.Success
	}
	return t.TextMuted
}

func historyTime(stamp string) (day, clock string) {
	ts, err := time.Parse(time.RFC3339, stamp)
	if err != nil {
		return "", ""
	}
	ts = ts.Local()
	now := time.Now()
	switch ts.Format(time.DateOnly) {
	case now.Format(time.DateOnly):
		day = T("今天")
	case now.AddDate(0, 0, -1).Format(time.DateOnly):
		day = T("昨天")
	default:
		day = ts.Format(time.DateOnly)
	}
	return day, ts.Format("15:04")
}

func historyElapsed(j Job) string {
	if j.Status == "running" {
		if start, err := time.Parse(time.RFC3339, j.Started); err == nil {
			return T("已运行 %s", max(time.Duration(0), time.Since(start)).Round(time.Second).String())
		}
	} else if j.MS > 0 {
		return T("用时 %s", (time.Duration(j.MS) * time.Millisecond).Round(time.Second).String())
	}
	return ""
}

func (s *nativeApp) taskRow(c *ui.Context, j Job) {
	t := c.Theme()
	day, clock := historyTime(j.Started)
	rowButton := ui.ButtonBase(c).Column().AlignItems(ui.Stretch).FillWidth().Padding(13, 15).Radius(14).Gap(7).Background(t.Surface).Border(1.5, t.Surface).FocusRingOffset(-3).Label(j.Peer + " " + j.ID)
	if sameTask(j, s.history.selected) {
		rowButton.Border(1.5, t.Accent)
	} else if rowButton.Hovered() {
		rowButton.Background(t.SurfaceHover)
	}
	rowButton.Children(func() {
		row(c, func() {
			ui.Text(c, j.Peer).Grow(1).MinWidth(0).SingleLine().Tooltip(j.Peer).FontWeight(600)
			statusBadge(c, historyStatus(j), historyColor(c.Theme(), j))
		})
		ui.Text(c, strings.Join(strings.Fields(j.Cmd), " ")).Font(monoFont).FontSize(12).SingleLine().Tooltip(j.Cmd)
		muted(c, strings.TrimSpace(day+" "+clock+"  "+historyElapsed(j)))
	})
	if rowButton.Clicked() {
		s.followTask(j)
	}
	rowButton.ContextMenu(func(m *ui.Menu) {
		if m.Item(T("查看输出")).Chosen() {
			s.followTask(j)
		}
		if m.Item(T("复制命令")).Chosen() {
			s.d.Copy(j.Cmd)
		}
		if m.Item(T("复制任务 ID")).Chosen() {
			s.d.Copy(j.ID)
		}
		if j.Status == "running" && m.Item(T("终止")).Disabled(s.busy).Chosen() {
			s.stopTask(j)
		}
	})
}

func (s *nativeApp) stopTask(j Job) {
	s.confirm(T("终止这个任务？"), T("%s：%s\n\n任务和它启动的所有进程都会结束。", j.Peer, clip(j.Cmd, 200)), T("终止"), true, func() {
		s.run(func() error { return s.d.KillJob(s.ctx, j.Peer, j.ID) }, func() {
			s.toast(T("任务已终止"))
			s.loadHistory()
		})
	})
}

func (s *nativeApp) taskOutput(c *ui.Context, height float32) {
	h := &s.history
	j := h.selected
	row(c, func() {
		ui.Text(c, j.Peer).Grow(1).MinWidth(0).SingleLine().Tooltip(j.Peer).Bold()
		statusBadge(c, historyStatus(j), historyColor(c.Theme(), j))
		if j.Status == "running" {
			s.btn(c, "stop-job", T("终止"), "danger", func() { s.stopTask(j) })
		}
	})
	ui.Text(c, j.Cmd).Font(monoFont).FontSize(13).MaxLines(2).Tooltip(j.Cmd).Selectable()
	ui.Row(c).FillWidth().Gap(4).Wrap().Children(func() {
		s.copy(c, "copy-command", T("复制命令"), j.Cmd)
		s.copy(c, "copy-id", T("复制任务 ID"), j.ID)
		if !h.outputList.AtEnd() && len(h.log.lines) > 0 {
			s.btn(c, "jump-tail", T("回到底部"), "quiet", h.outputList.ScrollToEnd)
		}
	})
	if h.logError != "" {
		note(c, h.logError)
	}
	if len(h.log.lines) == 0 {
		if h.following {
			muted(c, T("正在读取…"))
		} else if h.logError == "" {
			muted(c, T("没有输出"))
		}
		return
	}
	if h.log.lostBytes > 0 {
		muted(c, T("已省略 %d 行，合计 %d 字节。查看完整日志", h.log.lostLines, h.log.lostBytes))
		ui.Text(c, fmt.Sprintf("agent-cli-x job logs %s %s --full", j.Peer, j.ID)).Font(monoFont).FontSize(12).Selectable()
	}
	// A virtualized list can build its rows after another list handles a
	// click. Keep this frame's length, keys and text on the same snapshot.
	lines, offset := h.log.lines, h.log.lostLines
	h.outputList.Key = func(i int) any { return offset + int64(i) }
	ui.List(c.Key("output-list"), &h.outputList, len(lines), func(i int) {
		ui.Text(c, lines[i]).Font(monoFont).FontSize(12).MinHeight(17).FillWidth().Selectable()
	}).FillWidth().Height(max(float32(150), height-105)).Padding(12).Radius(12).Background(c.Theme().Background)
}

func activityOp(op string) string {
	switch op {
	case "pair":
		return T("机器配对")
	case "exec":
		return T("执行命令")
	case "job_start":
		return T("启动任务")
	case "job_end":
		return T("任务结束")
	case "job_kill":
		return T("终止任务")
	case "write":
		return T("写入文件")
	case "edit":
		return T("修改文件")
	case "put":
		return T("上传")
	case "get":
		return T("下载")
	case "sync":
		return T("同步")
	case "rm":
		return T("删除")
	case "rollback":
		return T("撤销")
	case "purge":
		return T("清理备份")
	case "ls":
		return T("列目录")
	case "find":
		return T("查找")
	case "grep":
		return T("搜索")
	case "read":
		return T("读取")
	case "upgrade":
		return T("升级")
	case "restart":
		return T("重启服务")
	case "stop":
		return T("停止服务")
	case "set_port":
		return T("更换端口")
	case "workspace":
		return T("改工作区")
	case "denied":
		return T("拒绝访问")
	case "auth_fail":
		return T("令牌无效")
	case "forward":
		return T("端口转发")
	case "net_connect":
		return T("网络代理")
	case "desktop_windows":
		return T("查看窗口")
	case "desktop_screenshot":
		return T("截屏")
	case "code_expired_stop":
		return T("授权到期")
	}
	return op
}

func activityMatches(a Activity, filter int) bool {
	switch filter {
	case 0:
		return true
	case 3:
		return !a.OK
	}
	switch a.Op {
	case "exec", "job_start", "job_end", "job_kill":
		return filter == 1
	case "write", "edit", "put", "get", "sync", "rm", "rollback", "purge", "ls", "find", "grep", "read":
		return filter == 2
	}
	return false
}

func (s *nativeApp) activityPage(c *ui.Context) {
	h := &s.history
	row(c, func() {
		if ui.Segmented(c.Key("activity-filter"), &h.actFilter, T("全部"), T("命令"), T("文件"), T("失败")).Label(T("按类型筛选")).Changed() {
			h.activityList = ui.ListState{}
		}
		spacer(c)
		s.historyActions(c)
	})
	if h.loading && !h.loaded {
		muted(c, T("正在读取…"))
		return
	}
	var indexes []int
	for i, a := range h.activity {
		if activityMatches(a, h.actFilter) {
			indexes = append(indexes, i)
		}
	}
	if len(h.activity) == 0 {
		empty(c, pageIcons["activity"], T("没有记录"), T("其他机器访问本机后，每次操作都会记录在这里，文件改动可以撤销。"), nil)
		return
	}
	card(c, func() {
		if len(indexes) == 0 {
			muted(c, T("没有符合条件的记录"))
			return
		}
		_, height := c.Size()
		ui.List(c.Key("activity-list"), &h.activityList, len(indexes), func(i int) {
			a := h.activity[indexes[i]]
			day, clock := historyTime(a.TS)
			var last string
			if i > 0 {
				last, _ = historyTime(h.activity[indexes[i-1]].TS)
			}
			ui.Column(c).FillWidth().Gap(7).PaddingY(7).Children(func() {
				if day != "" && day != last {
					title(c, day)
				}
				s.activityRow(c, clock, a)
				line(c)
			})
		}).FillWidth().Height(max(float32(280), height-270))
	})
}

var historyGuest = regexp.MustCompile("^acx-guest-[0-9a-f]{16}$")

func (s *nativeApp) activityRow(c *ui.Context, clock string, a Activity) {
	op := activityOp(a.Op)
	who := a.Caller
	switch {
	case who == "default":
		who = T("默认令牌")
	case historyGuest.MatchString(who):
		who = ""
	}
	undo := func() {
		s.confirm(T("撤销这次改动？"), T("%s：%s\n\n文件会恢复到这次操作之前的内容，之后的修改也会丢失。", op, a.Text), T("撤销"), true, func() {
			s.run(func() error { return s.d.Undo(s.ctx, a.OpID) }, func() { s.toast(T("已撤销")); s.loadHistory() })
		})
	}
	widget := ui.Row(c).FillWidth().Gap(10).AlignItems(ui.Center)
	widget.Children(func() {
		ui.Column(c).Width(115).Gap(4).Children(func() {
			muted(c, clock)
			ui.Text(c, op).FontSize(14).MaxLines(2).Tooltip(op)
		})
		group(c, func() {
			if a.Text != "" {
				ui.Text(c, a.Text).FontSize(14).MaxLines(2).Tooltip(a.Text).Selectable()
			}
			meta := strings.TrimSpace(who + "  " + a.IP + "  " + a.Note)
			if !a.OK {
				meta = T("失败") + "  " + meta
			}
			if meta != "" {
				color := c.Theme().TextMuted
				if !a.OK {
					color = c.Theme().Danger
				}
				ui.Text(c, meta).FontSize(13).TextColor(color).MaxLines(2).Tooltip(meta)
			}
		})
		if a.Undone {
			badge(c, T("已撤销"), false)
		} else if a.Undo {
			s.btn(c, "undo-"+a.OpID, T("撤销"), "quiet", undo)
		}
	})
	widget.ContextMenu(func(m *ui.Menu) {
		if a.Text != "" && m.Item(T("复制内容")).Chosen() {
			s.d.Copy(a.Text)
		}
		if a.Undo && !a.Undone && m.Item(T("撤销")).Disabled(s.busy).Chosen() {
			undo()
		}
	})
}
