package main

import (
	"fmt"
	"regexp"
	"slices"
	"strings"

	"github.com/egoist/mygo/ui"
)

func (s *nativeApp) settingsPage(c *ui.Context) {
	o := s.overview
	card(c, func() {
		title(c, T("常规"))
		s.preferenceOptions(c, "language", T("语言"), o.Settings.Language, []string{"system", "zh", "en"}, []string{T("跟随系统"), "中文", "English"}, func(v string) {
			opts := o.Settings
			opts.Language = v
			s.saveDesktopSettings(opts, nil)
		})
		s.preferenceOptions(c, "theme", T("外观"), o.Settings.Theme, []string{"system", "light", "dark"}, []string{T("跟随系统"), T("浅色"), T("深色")}, func(v string) {
			opts := o.Settings
			opts.Theme = v
			s.saveDesktopSettings(opts, nil)
		})
		line(c)
		s.toggle(c, "notify", T("系统通知"), o.Settings.Notify, false, func(v bool) {
			opts := o.Settings
			opts.Notify = v
			s.saveDesktopSettings(opts, nil)
		})
		muted(c, T("机器掉线、恢复，以及后台任务结束时提醒"))
		if o.CLIPath != "" && s.boot != "unsupported" {
			line(c)
			s.bootSettings(c)
		}
		line(c)
		s.toggle(c, "open-login", T("登录后自动打开"), o.OpenAtLogin, false, func(v bool) {
			s.run(func() error { return s.d.SetOpenAtLogin(v) }, func() { s.overview.OpenAtLogin = v; s.reload() })
		})
		muted(c, T("在托盘中运行，持续关注机器状态"))
	})

	card(c, func() {
		title(c, T("AI 助手"))
		muted(c, T("安装技能后，可以直接对助手说“在某台机器上跑测试”"))
		if s.skillsErr != "" {
			note(c, T("无法读取技能状态")+" · "+s.skillsErr)
			row(c, func() { s.btn(c, "retry-skills", T("重试"), "", s.reload) })
		}
		for _, skill := range s.skills {
			line(c)
			s.skillSettings(c, skill)
		}
	})
	s.aboutCard(c)
}

func (s *nativeApp) aboutCard(c *ui.Context) {
	o := s.overview
	version := o.CLIVersion
	if version == "" {
		version = T("未安装")
	}
	desktop, cli := T("桌面版 %s", o.AppVersion), T("命令行 %s", version)
	card(c, func() {
		row(c, func() {
			title(c, T("关于 Agent CLI X"))
			spacer(c)
			s.copy(c, "copy-version", T("复制版本信息"), "Agent CLI X\n"+desktop+"\n"+cli)
		})
		muted(c, T("让 AI 助手在已配对的机器上执行命令、同步文件和查看任务进度。"))
		line(c)
		row(c, func() {
			label, description := T("检查更新"), T("免安装版，更新会直接替换当前程序")
			if s.update != "" {
				label, description = T("更新"), T("可以更新到 %s", s.update)
			}
			group(c, func() { body(c, desktop); muted(c, description) })
			s.btn(c, "check-update", label, "", s.updateDialog)
		})
		line(c)
		body(c, cli)
		if o.CLIPath != "" {
			ui.Text(c, o.CLIPath).FontSize(13).TextColor(c.Theme().TextMuted).Selectable()
		}
		line(c)
		row(c, func() {
			docs := "/blob/master/docs/reference.zh-CN.md"
			if useEnglish.Load() {
				docs = "/blob/master/docs/reference.md"
			}
			s.projectLink(c, "project", T("项目主页"), "")
			s.projectLink(c, "open-docs", T("使用文档"), docs)
			s.projectLink(c, "releases", T("版本发布"), "/releases")
			s.projectLink(c, "issues", T("反馈问题"), "/issues")
		})
	})
}

func (s *nativeApp) projectLink(c *ui.Context, key, label, path string) {
	s.btn(c, key, label, "quiet", func() {
		c.OpenURLThen(repoURL+path, s.fail)
	})
}

func (s *nativeApp) preferenceOptions(c *ui.Context, key, label, value string, values, labels []string, apply func(string)) {
	row(c, func() {
		body(c, label)
		spacer(c)
		index := max(0, slices.Index(values, value))
		if ui.Segmented(c.Key(key), &index, labels...).Label(label).Disabled(s.busy).Changed() {
			apply(values[index])
		}
	})
}

func (s *nativeApp) saveDesktopSettings(opts Settings, after func()) {
	s.run(func() error { return s.d.SaveSettings(opts) }, func() {
		s.overview.Settings = opts
		s.reload()
		if after != nil {
			after()
		}
	})
}

func (s *nativeApp) bootSettings(c *ui.Context) {
	label := T("开机运行本机服务")
	if s.boot == "" {
		row(c, func() {
			body(c, label)
			spacer(c)
			muted(c, T("正在读取…"))
		})
		return
	}
	if s.boot == "unknown" {
		row(c, func() {
			group(c, func() { body(c, label); muted(c, T("无法读取计划任务")) })
			s.btn(c, "retry-boot", T("重试"), "", s.reload)
		})
		return
	}
	set := func(on bool) {
		var changed error
		s.run(func() error { changed = s.d.SetBoot(s.ctx, on); return nil }, func() {
			s.reload()
			if changed != nil {
				s.fail(changed)
			}
		})
	}
	repair := s.boot == "misconfigured"
	s.toggle(c, "boot", label, repair || s.boot == "enabled", false, set)
	if repair {
		row(c, func() {
			muted(c, T("自启任务需要修复"))
			spacer(c)
			s.btn(c, "repair-boot", T("修复"), "", func() { set(true) })
		})
	} else {
		muted(c, T("重启后无需登录即可连接。仅修改计划任务，不调整防火墙。"))
	}
}

func (s *nativeApp) skillSettings(c *ui.Context, skill Skill) {
	description := T("未安装")
	switch {
	case skill.State == "current":
		description = T("已安装")
	case skill.State == "different":
		description = T("已安装，但内容与当前版本不同")
	case !skill.Present:
		description = T("未安装，本机似乎没有使用这个助手")
	}
	row(c, func() {
		group(c, func() { body(c, skill.Name); muted(c, description) })
		if skill.State == "current" {
			badge(c, T("最新"), true)
			return
		}
		install := func() {
			s.run(func() error { return s.d.InstallSkill(s.ctx, skill.ID) }, func() {
				s.toast(T("已为 %s 安装技能", skill.Name))
				s.reload()
			})
		}
		if skill.State == "different" {
			s.btn(c, "skill-"+skill.ID, T("更新"), "", func() {
				s.confirm(T("更新 %s 的技能？", skill.Name), T("%s\n\n如果你手动改过这个文件，改动会被覆盖。", skill.Path), T("更新"), false, install)
			})
		} else {
			s.btn(c, "skill-"+skill.ID, T("安装"), "", install)
		}
	})
}

func (s *nativeApp) updateDialog() {
	version := s.update
	if version == "" {
		s.run(func() error {
			var err error
			version, err = s.d.CheckUpdate(s.ctx)
			return err
		}, func() {
			s.update = version
			if version != "" {
				s.updateDialog()
			} else {
				s.toast(T("已是最新版本"))
			}
		})
		return
	}
	s.progress = Progress{}
	s.dialog(T("更新到 %s", version), func(c *ui.Context) {
		body(c, T("从 %s 更新到 %s。下载并校验后替换当前程序，然后自动重新打开。", s.overview.AppVersion, version))
		if s.busy {
			fraction := 0.1
			if p := s.progress; p.Total > 0 {
				fraction = min(1, float64(p.Done)/float64(p.Total))
			}
			ui.Progress(c, fraction).FillWidth()
		}
		row(c, func() {
			s.projectLink(c, "release-notes", T("更新内容"), "/releases")
			spacer(c)
			s.btn(c, "apply-update", T("更新并重新打开"), "primary", func() {
				s.progress = Progress{}
				s.run(func() error { return s.d.ApplyUpdate(s.ctx, version) }, nil)
			})
		})
	})
}

var invalidComputerName = regexp.MustCompile("[^A-Za-z0-9_-]+")

func welcomeFolder(folders []Folder, f Folder) []Folder {
	for _, existing := range folders {
		if strings.EqualFold(existing.Path, f.Path) {
			return folders
		}
	}
	base := f.Name
	for n := 2; slices.ContainsFunc(folders, func(other Folder) bool { return strings.EqualFold(other.Name, f.Name) }); n++ {
		f.Name = fmt.Sprintf("%s-%d", base, n)
	}
	return append(folders, f)
}

func (s *nativeApp) welcome(after func()) {
	name := strings.Trim(invalidComputerName.ReplaceAllString(s.overview.Hostname, "-"), "-_")
	if name == "" {
		name = "my-pc"
	}
	var folders []Folder
	// Only an explicit check enables the combined autostart/firewall command.
	autostart := false
	selected := map[string]bool{}
	s.dialog(T("让 AI 助手用上你所有的机器"), func(c *ui.Context) {
		body(c, T("只需设置一次。之后其他机器可以通过邀请访问这台电脑。"))
		s.field(c, "welcome-name", T("这台电脑叫什么"), T("其他机器会看到这个名称"), &name, false)
		line(c)
		row(c, func() {
			title(c, T("开放哪些目录"))
			spacer(c)
			s.btn(c, "welcome-pick", T("选择目录"), "", func() {
				var folder *Folder
				s.run(func() error {
					var err error
					folder, err = s.d.PickFolder(s.ctx)
					return err
				}, func() {
					if folder != nil {
						folders = welcomeFolder(folders, *folder)
					}
				})
			})
		})
		if len(folders) == 0 {
			note(c, T("不选则开放你的整个用户目录"))
		} else {
			muted(c, T("其他机器只能读写这些目录里的文件"))
		}
		remove := -1
		for i, f := range folders {
			row(c, func() {
				group(c, func() {
					body(c, f.Name)
					ui.Text(c, f.Path).FontSize(13).TextColor(c.Theme().TextMuted).MaxLines(2).Tooltip(f.Path)
				})
				s.btn(c, "welcome-remove-"+f.Name, T("移除"), "quiet", func() { remove = i })
			})
		}
		if remove >= 0 {
			folders = slices.Delete(folders, remove, remove+1)
		}
		line(c)
		ui.Checkbox(c.Key("welcome-boot"), &autostart, T("开机自动启动，并允许通过防火墙")).Disabled(s.busy)
		muted(c, T("会弹出一次管理员确认。不开启的话，重启后其他机器将无法访问"))
		var picked []string
		heading := false
		for _, skill := range s.skills {
			if !skill.Present || skill.State != "missing" {
				continue
			}
			if !heading {
				title(c, T("教会 AI 助手使用"))
				heading = true
			}
			on := selected[skill.ID]
			ui.Checkbox(c.Key("welcome-"+skill.ID), &on, skill.Name).Disabled(s.busy)
			selected[skill.ID] = on
			if on {
				picked = append(picked, skill.ID)
			}
		}
		ui.Row(c).FillWidth().Gap(8).Wrap().Children(func() {
			s.btn(c, "welcome-start", T("开始使用"), "primary", func() {
				opts := StartOptions{Name: strings.TrimSpace(name), Folders: slices.Clone(folders), Autostart: autostart, Skills: picked}
				var warnings []string
				s.run(func() error {
					var err error
					warnings, err = s.d.Start(s.ctx, opts)
					return err
				}, func() {
					s.overview.Initialized = true
					s.closeDialog()
					s.reload()
					if len(warnings) > 0 {
						s.toast(strings.Join(warnings, "\n"))
					} else {
						s.toast(T("设置完成，本机可以被访问了"))
					}
					if after != nil {
						after()
					}
				})
			})
			s.btn(c, "welcome-skip", T("跳过，我只连接其他机器"), "quiet", func() {
				opts := s.overview.Settings
				opts.SkipSetup = true
				s.saveDesktopSettings(opts, s.closeDialog)
			})
		})
	})
}
