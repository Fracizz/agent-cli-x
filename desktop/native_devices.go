package main

import (
	"cmp"
	"encoding/json"
	"net"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/egoist/mygo/ui"
)

type deviceState struct {
	query  string
	filter int
}

func deviceOS(m Machine) string {
	switch m.OS {
	case "windows":
		return "Windows"
	case "linux":
		return "Linux"
	case "macos":
		return "macOS"
	}
	return m.OS
}

func deviceStatus(m Machine) string {
	switch m.State {
	case "online":
		return T("在线")
	case "offline":
		return T("离线")
	case "error":
		return T("无法访问")
	default:
		return T("正在检查")
	}
}

func deviceUpgradeAvailable(m Machine, local string) bool {
	cmp, ok := compareVersions(m.Version, local)
	return m.RestrictedWorkspace == "" && m.State == "online" && ok && cmp < 0
}

func deviceLabels(m Machine) (name, detail string) {
	host, _, err := net.SplitHostPort(m.Addr)
	if err != nil {
		host = strings.Trim(m.Addr, "[]")
	}
	alias := host
	if strings.Contains(host, ":") {
		alias = "ip6-" + strings.NewReplacer(":", "-", "%", "-").Replace(host)
	}
	if m.RestrictedWorkspace != "" {
		return m.Name, T("受限工作区 %s", m.RestrictedWorkspace)
	}
	if m.Name == alias {
		return host, cmp.Or(m.Hostname, m.NodeName, m.Addr)
	}
	return m.Name, m.Addr
}

func deviceRank(m Machine) int {
	switch m.State {
	case "online":
		return 0
	case "offline":
		return 2
	}
	return 1
}

func (d deviceState) visible(machines []Machine) []Machine {
	terms := strings.Fields(strings.ToLower(d.query))
	list := make([]Machine, 0, len(machines))
	for _, m := range machines {
		if d.filter != 0 && (m.State == "online") != (d.filter == 1) {
			continue
		}
		if len(terms) > 0 {
			fields := strings.ToLower(strings.Join([]string{m.Name, m.Addr, m.Hostname, m.NodeName, m.Remark, deviceOS(m)}, " "))
			if slices.ContainsFunc(terms, func(term string) bool { return !strings.Contains(fields, term) }) {
				continue
			}
		}
		list = append(list, m)
	}
	slices.SortFunc(list, func(a, b Machine) int {
		return cmp.Or(cmp.Compare(deviceRank(a), deviceRank(b)), strings.Compare(a.Name, b.Name))
	})
	return list
}

func (s *nativeApp) deviceRelation(name string) Relation {
	for _, r := range s.relations.Machines {
		if r.Machine == name {
			return r
		}
	}
	return Relation{Machine: name, Kind: relationUnknown}
}

var deviceGuest = regexp.MustCompile(`^acx-guest-[0-9a-f]{16}$`)

func deviceRelationText(r Relation) string {
	switch r.Kind {
	case relationBoth:
		guessed := ""
		if r.Guess {
			guessed = T("（根据访问记录推断）")
		}
		if deviceGuest.MatchString(r.Token) {
			return T("双向") + guessed
		}
		token := r.Token
		if token == "default" {
			token = T("“默认令牌”")
		}
		return T("双向：它也可以访问本机，使用令牌 %s%s", token, guessed)
	case relationOut:
		if r.Stale {
			return T("单向：本机可以访问它。它登记过本机，但令牌已失效")
		}
		return T("单向：本机可以访问它，它不能访问本机")
	default:
		return T("本机可以访问它；它能否访问本机还不能确认，需要对方在线且版本不低于 0.0.28")
	}
}

func deviceRelationLabel(r Relation) string {
	switch r.Kind {
	case relationBoth:
		return T("互相可访问")
	case relationOut:
		return T("仅本机可访问它")
	default:
		return T("本机可访问它")
	}
}

func deviceVisitor(v Visitor) (name, details string) {
	name, source := v.Token, v.IP
	switch {
	case v.Token == "default":
		name, source = cmp.Or(v.IP, v.Hostname, T("默认令牌")), T("使用默认令牌")
	case deviceGuest.MatchString(v.Token):
		name = cmp.Or(v.IP, v.Hostname, T("等待连接 · %s", v.Token[len(v.Token)-4:]))
		source = v.Hostname
	}
	when := func(value string) string {
		if t, err := time.Parse(time.RFC3339, value); err == nil {
			return t.Local().Format("2006-01-02 15:04")
		}
		return value
	}
	parts := []string{}
	if source != "" && source != name {
		parts = append(parts, source)
	}
	if v.Last == "" {
		parts = append(parts, T("还没有访问过"))
	} else {
		parts = append(parts, T("%s 访问过", when(v.Last)))
	}
	if v.Expires != "" {
		parts = append(parts, T("%s 到期", when(v.Expires)))
	}
	return name, strings.Join(parts, " · ")
}

func (s *nativeApp) devicesActions(c *ui.Context) {
	s.btn(c, "refresh-machines", T("刷新"), "quiet", func() {
		var machines []Machine
		var relations RelationMap
		s.run(func() error {
			var err error
			machines, err = s.d.Refresh(s.ctx)
			if err != nil {
				return err
			}
			relations, err = s.d.Relations(s.ctx)
			return err
		}, func() { s.machines, s.relations = machines, relations })
	})
	if len(s.machines)+len(s.relations.Incoming) == 0 {
		return // 空页面中间已有这两个按钮
	}
	s.btn(c, "invite-machine", T("邀请访问本机"), "", func() { s.inviteDialog("", nil) })
	s.btn(c, "add-machine", T("添加机器"), "primary", func() { s.addDialog(nil, "") })
}

func (s *nativeApp) devicesPage(c *ui.Context) {
	if len(s.machines) == 0 && len(s.relations.Incoming) == 0 {
		empty(c, pageIcons["machines"], T("还没有机器"), T("在另一台电脑上打开 agent-cli-x，点“邀请访问本机”，把生成的命令发过来，粘贴到这里即可。"), func() {
			s.btn(c, "empty-add-machine", T("添加机器"), "primary", func() { s.addDialog(nil, "") })
			s.btn(c, "empty-invite", T("邀请访问本机"), "", func() { s.inviteDialog("", nil) })
		})
		return
	}
	var upgrades []Machine
	online := 0
	for _, m := range s.machines {
		if m.State == "online" {
			online++
		}
		if deviceUpgradeAvailable(m, s.overview.CLIVersion) {
			upgrades = append(upgrades, m)
		}
	}
	settings := s.overview.Settings
	showMap := settings.DeviceMap
	row(c, func() {
		if showMap {
			ui.Text(c, T("箭头指向被访问的一方")).Grow(1).MinWidth(0).FontSize(13).TextColor(c.Theme().TextMuted).SingleLine()
		} else {
			count := func(label string, n int) string { return label + " " + strconv.Itoa(n) }
			ui.Segmented(c.Key("device-filter"), &s.devices.filter, count(T("全部"), len(s.machines)), count(T("在线"), online), count(T("离线"), len(s.machines)-online)).Shrink(0).Label(T("按状态筛选"))
			ui.TextInput(c.Key("search-machines"), &s.devices.query).Grow(1).MinWidth(0).Label(T("搜索机器")).Placeholder(T("搜索名称、地址、备注"))
		}
		if len(upgrades) > 1 {
			s.btn(c, "upgrade-all", T("全部升级（%d 台）", len(upgrades)), "", func() { s.upgradeDevices(upgrades) })
		}
		layout := 0
		if settings.DeviceList {
			layout = 1
		}
		if showMap {
			layout = 2
		}
		if ui.Segmented(c.Key("device-layout"), &layout, T("卡片"), T("列表"), T("关系图")).Shrink(0).Label(T("显示方式")).Disabled(s.busy).Changed() {
			settings.DeviceList, settings.DeviceMap = layout == 1, layout == 2
			s.run(func() error { return s.d.SaveSettings(settings) }, func() { s.overview.Settings = settings; s.reload() })
		}
	})
	if showMap {
		s.deviceMap(c)
		return
	}
	list := s.devices.visible(s.machines)
	if len(list) == 0 && len(s.machines) > 0 {
		muted(c, T("没有符合条件的机器"))
	}
	if !settings.DeviceList {
		s.deviceCards(c, list)
	} else if len(list) > 0 {
		deviceList(c, func() {
			for i, m := range list {
				if i > 0 {
					line(c)
				}
				s.deviceRow(c, m)
			}
		})
	}
	if len(s.relations.Incoming) > 0 {
		ui.Column(c).Gap(3).Padding(8, 0, 0, 0).Children(func() {
			ui.Text(c, T("只能访问本机")).FontSize(14).FontWeight(650)
			muted(c, T("它们可以访问本机，但不在你的机器列表里"))
		})
		deviceList(c, func() {
			for i, v := range s.relations.Incoming {
				if i > 0 {
					line(c)
				}
				name, details := deviceVisitor(v)
				ui.Row(c).FillWidth().Padding(10, 14).Gap(8).AlignItems(ui.Center).Children(func() {
					group(c, func() { ui.Text(c, name).FontWeight(600); muted(c, details) })
					id := v.Token + "-" + v.IP
					s.copy(c, "visitor-copy-"+id, T("复制名称"), name)
					s.btn(c, "visitor-"+id, T("管理访问权限"), "quiet", func() { s.goPage("access") })
				})
			}
		})
	}
}

func deviceList(c *ui.Context, draw func()) {
	lift(c, ui.Column(c).FillWidth().Shrink(0).Background(c.Theme().Surface).Radius(16).Clip()).Children(draw)
}

func deviceColor(t *ui.Theme, m Machine) ui.Color {
	switch m.State {
	case "online":
		return t.Success
	case "error":
		return t.Danger
	}
	return t.TextMuted
}

func deviceIcon(system string) *ui.SVG {
	if icon := osIcons[system]; icon != nil {
		return icon
	}
	return pageIcons["machines"]
}

// systemTile 用颜色区分系统，不看文字也能分辨。
func systemTile(c *ui.Context, m Machine, size float32) {
	t := c.Theme()
	color := t.TextMuted
	switch m.OS {
	case "windows":
		color = t.Accent
	case "linux":
		color = t.Warning
	case "macos":
		color = ui.Hex("#7656c9")
		if t.Dark {
			color = ui.Hex("#b9a2f5")
		}
	}
	iconTile(c, deviceIcon(m.OS), size, color).Tooltip(strings.TrimSpace(deviceOS(m) + " " + m.Arch))
}

func (s *nativeApp) deviceCards(c *ui.Context, list []Machine) {
	t := c.Theme()
	w, _ := c.Size()
	columns := min(max(int((w-s.sidebarWidth()-40)/286), 2), 4)
	ui.Grid(c).FillWidth().Columns(columns).Gap(16).Children(func() {
		for _, m := range list {
			s.deviceCard(c, m)
		}
		if s.devices.query != "" || s.devices.filter != 0 {
			return
		}
		add := ui.ButtonBase(c.Key("add-card")).Column().Height(deviceCardHeight).MinWidth(0).Padding(0, 12).Gap(6).Radius(16).Center().Border(1.5, t.Accent.Alpha(.45)).BorderStyle(ui.BorderDashed).Label(T("粘贴对方发来的邀请命令")).Disabled(s.busy)
		if add.Hovered() {
			add.Background(t.Surface)
		}
		add.Children(func() {
			ui.Icon(c, iconPlus).Size(24, 24).TextColor(t.Accent)
			ui.Text(c, T("添加机器")).FontWeight(650).TextColor(t.Accent).SingleLine()
			muted(c, T("粘贴对方发来的邀请命令"))
		})
		if add.Clicked() {
			s.addDialog(nil, "")
		}
	})
}

const deviceCardHeight = 158

func (s *nativeApp) deviceCard(c *ui.Context, m Machine) {
	t := c.Theme()
	name, detail := deviceLabels(m)
	relation := s.deviceRelation(m.Name)
	menu := func(menu *ui.Menu) { s.deviceMenu(c, menu, m, relation) }
	card := lift(c, ui.ButtonBase(c.Key("machine-"+m.Name)).Column().AlignItems(ui.Stretch).Justify(ui.Start).Height(deviceCardHeight).MinWidth(0).Padding(16).Gap(10).Radius(16).Background(t.Surface).Border(1, t.Surface).Label(name).Cursor(ui.CursorPointer).Disabled(s.busy))
	if card.Pressed() {
		card.Background(t.SurfacePressed)
	}
	if card.Hovered() || card.FocusVisible() {
		card.Border(1, t.Accent)
	}
	card.ContextMenu(menu)
	card.Children(func() {
		ui.Row(c).FillWidth().Gap(12).AlignItems(ui.Center).Children(func() {
			systemTile(c, m, 46)
			ui.Column(c).Grow(1).MinWidth(0).Gap(2).Children(func() {
				ui.Text(c, name).FillWidth().FontSize(16).FontWeight(650).SingleLine().Tooltip(name)
				parts := []string{m.Remark}
				if detail != m.Addr {
					parts = []string{detail, m.Remark} // 用 IP 登记的机器在这里显示电脑名
				}
				if note := joinParts(parts); note != "" {
					ui.Text(c, note).FillWidth().FontSize(13).TextColor(t.TextMuted).SingleLine().Tooltip(note)
				}
			})
			ui.Row(c).Shrink(0).Tooltip(cmp.Or(m.Error, deviceStatus(m))).Children(func() { statusBadge(c, deviceStatus(m), deviceColor(t, m)) })
		})
		ui.Row(c).FillWidth().Height(24).Gap(8).AlignItems(ui.Center).Children(func() {
			ui.Text(c, m.Addr).MinWidth(0).SingleLine().Font(monoFont).FontSize(12).TextColor(t.TextMuted).Tooltip(m.Addr)
			if m.Version != "" {
				ui.Text(c, m.Version).Shrink(0).SingleLine().FontSize(12).TextColor(t.TextMuted).Tooltip(T("版本"))
			}
			spacer(c)
			if deviceUpgradeAvailable(m, s.overview.CLIVersion) {
				if chip(c, "upgrade-"+m.Name, T("可升级"), t.Warning).Tooltip(T("升级到 %s", s.overview.CLIVersion)).Clicked() {
					s.upgradeDevice(m)
				}
			}
		})
		spacer(c)
		ui.Row(c).FillWidth().Height(28).Gap(6).AlignItems(ui.Center).Children(func() {
			ui.Row(c).Grow(1).MinWidth(0).Gap(6).AlignItems(ui.Center).Tooltip(deviceRelationText(relation)).Children(func() {
				ui.Icon(c, relationIcon(relation)).Size(15, 15).Shrink(0).TextColor(t.TextMuted)
				ui.Text(c, deviceRelationLabel(relation)).MinWidth(0).FontSize(13).TextColor(t.TextMuted).SingleLine()
			})
			if m.Jobs > 0 && chip(c, "jobs-"+m.Name, T("%d 个任务运行中", m.Jobs), t.Accent).Clicked() {
				s.goPage("jobs")
			}
			s.moreButton(c, m.Name, name, menu)
		})
	})
	if card.Clicked() {
		s.machineDrawer(m.Name)
	}
}

func joinParts(parts []string) string {
	return strings.Join(slices.DeleteFunc(parts, func(p string) bool { return p == "" }), " · ")
}

func relationIcon(r Relation) *ui.SVG {
	if r.Kind == relationBoth {
		return iconBoth
	}
	return iconOut
}

func (s *nativeApp) moreButton(c *ui.Context, key, name string, menu func(*ui.Menu)) {
	t := c.Theme()
	more := ui.ButtonBase(c.Key("more-"+key)).Size(28, 28).Shrink(0).Radius(8).Label(T("%s 的更多操作", name)).Disabled(s.busy)
	if more.Hovered() {
		more.Background(t.SurfacePressed)
	}
	more.Children(func() { ui.Icon(c, iconMore).Size(18, 18).TextColor(t.TextMuted) })
	more.Menu(menu)
}

// deviceRow 每台机器一行，各列对齐，方便扫读。窄窗口里地址并入备注那一行。
func (s *nativeApp) deviceRow(c *ui.Context, m Machine) {
	t := c.Theme()
	name, detail := deviceLabels(m)
	relation := s.deviceRelation(m.Name)
	r := ui.ButtonBase(c.Key("machine-"+m.Name)).FillWidth().Height(60).Padding(0, 10, 0, 14).Gap(12).AlignItems(ui.Center).Justify(ui.Start).Label(name).Cursor(ui.CursorPointer).FocusRingOffset(-2).Disabled(s.busy)
	if r.Pressed() {
		r.Background(t.SurfacePressed)
	} else if r.Hovered() {
		r.Background(t.SurfaceHover)
	}
	menu := func(menu *ui.Menu) { s.deviceMenu(c, menu, m, relation) }
	r.ContextMenu(menu)
	r.Children(func() {
		systemTile(c, m, 36)
		ui.Column(c).Grow(1).Basis(0).MinWidth(0).Gap(3).Children(func() {
			ui.Row(c).FillWidth().Gap(8).AlignItems(ui.Center).Children(func() {
				ui.Text(c, name).MinWidth(0).FontWeight(650).SingleLine().Tooltip(name)
				if deviceUpgradeAvailable(m, s.overview.CLIVersion) {
					if chip(c, "upgrade-"+m.Name, T("可升级"), t.Warning).Tooltip(T("升级到 %s", s.overview.CLIVersion)).Clicked() {
						s.upgradeDevice(m)
					}
				}
			})
			parts := []string{}
			if detail != m.Addr {
				parts = append(parts, detail) // 用 IP 登记的机器在这里显示电脑名
			}
			if m.Remark != "" {
				parts = append(parts, m.Remark)
			}
			if s.compact {
				parts = append(parts, m.Addr)
			} else {
				parts = append(parts, strings.TrimSpace(deviceOS(m)+" "+m.Version))
			}
			note := joinParts(parts)
			ui.Text(c, note).FillWidth().SingleLine().FontSize(12).TextColor(t.TextMuted).Tooltip(note)
		})
		if !s.compact {
			ui.Text(c, m.Addr).Width(165).Shrink(0).SingleLine().Font(monoFont).FontSize(12).TextColor(t.TextMuted).Tooltip(m.Addr)
		}
		ui.Row(c).Width(122).Shrink(0).Gap(6).AlignItems(ui.Center).Tooltip(deviceRelationText(relation)).Children(func() {
			ui.Icon(c, relationIcon(relation)).Size(14, 14).Shrink(0).TextColor(t.TextMuted)
			ui.Text(c, deviceRelationLabel(relation)).MinWidth(0).FontSize(12).TextColor(t.TextMuted).SingleLine()
		})
		ui.Row(c).Width(104).Shrink(0).Children(func() {
			if m.Jobs > 0 && chip(c, "jobs-"+m.Name, T("%d 个任务运行中", m.Jobs), t.Accent).Clicked() {
				s.goPage("jobs")
			}
		})
		ui.Row(c).Width(76).Shrink(0).Gap(6).AlignItems(ui.Center).Children(func() {
			color := deviceColor(t, m)
			ui.Box(c).Size(7, 7).Shrink(0).Radius(4).Background(color)
			ui.Text(c, deviceStatus(m)).MinWidth(0).FontSize(12).FontWeight(500).TextColor(color).SingleLine().Tooltip(cmp.Or(m.Error, deviceStatus(m)))
		})
		s.moreButton(c, m.Name, name, menu)
	})
	if r.Clicked() {
		s.machineDrawer(m.Name)
	}
}

func deviceTile(c *ui.Context, id, label string) ui.Element {
	t := c.Theme()
	tile := ui.ButtonBase(c.Key(id)).Column().AlignItems(ui.Stretch).Justify(ui.Start).Clip().Label(label).MinWidth(0).Padding(12).Gap(6).Radius(14).Cursor(ui.CursorPointer)
	bg, border := t.Surface, t.Border
	if tile.Hovered() || tile.FocusVisible() {
		bg, border = t.SurfaceHover, t.TextMuted
	}
	if tile.Pressed() {
		bg = t.SurfacePressed
	}
	return tile.Background(bg).Border(1, border)
}

// mapNode 是关系图里的一台机器。
func (s *nativeApp) mapNode(c *ui.Context, m Machine) {
	t := c.Theme()
	name, details := deviceLabels(m)
	relation := s.deviceRelation(m.Name)
	tile := deviceTile(c, "machine-"+m.Name, name).FillWidth().Height(mapNodeHeight).Padding(10, 12).Tooltip(deviceRelationText(relation)).Disabled(s.busy)
	tile.ContextMenu(func(menu *ui.Menu) { s.deviceMenu(c, menu, m, relation) })
	tile.Children(func() {
		row(c, func() {
			ui.Box(c).Size(8, 8).Shrink(0).Radius(4).Background(deviceColor(t, m)).Tooltip(deviceStatus(m))
			ui.Text(c, name).Grow(1).MinWidth(0).FontWeight(600).SingleLine().Tooltip(name)
			if relation.Kind == relationUnknown {
				ui.Text(c, T("反向未确认")).TextColor(t.TextMuted).FontSize(11)
			}
		})
		if name == m.Name {
			details = cmp.Or(m.Remark, details)
		}
		ui.Text(c, details).FillWidth().SingleLine().Tooltip(details).TextColor(t.TextMuted).FontSize(13)
	})
	if tile.Clicked() {
		s.machineDrawer(m.Name)
	}
}

// Both connector lanes share the same center as the local node. The fixed
// node pitch also keeps links aligned after a resize or status reordering.
const (
	mapNodeHeight = 66
	mapNodeGap    = 12
	mapNodeStep   = mapNodeHeight + mapNodeGap
)

type deviceEdge struct {
	kind string
	dim  bool
}

func deviceLane(c *ui.Context, edges []deviceEdge, incoming bool, w, h float32) {
	t := c.Theme()
	ui.Box(c).Size(w, h).Draw(func(p *ui.Painter, r ui.Rect) {
		for i, edge := range edges {
			col := t.TextMuted
			if edge.kind == relationBoth {
				col = t.Success
			}
			if incoming {
				col = t.Warning
			}
			offset := float32(i) - float32(len(edges)-1)/2
			from := r.Y + r.H/2 + offset*min(float32(13), float32(54)/float32(max(1, len(edges)-1)))
			to := r.Y + r.H/2 + offset*mapNodeStep
			if incoming {
				from, to = to, from
			}
			x, end, mid := r.X+3, r.X+r.W-3, r.X+r.W/2
			curve := (&ui.Path{}).MoveTo(x, from).CubeTo(mid, from, mid, to, end, to)
			if edge.dim {
				curve.Dash(0, 4, 4)
			}
			p.StrokePath(curve, 1.5, col)
			arrow := func(x, y, dx float32) {
				p.StrokePath((&ui.Path{}).MoveTo(x+dx, y-4).LineTo(x, y).LineTo(x+dx, y+4), 1.5, col)
			}
			arrow(end, to, -6)
			if edge.kind == relationBoth {
				arrow(x, from, 6)
			}
		}
	})
}

func (s *nativeApp) deviceMap(c *ui.Context) {
	incoming := s.relations.Incoming
	left := make([]deviceEdge, len(incoming))
	for i, v := range incoming {
		left[i] = deviceEdge{"in", v.Last == ""}
	}
	machines := deviceState{}.visible(s.machines)
	order := map[string]int{relationBoth: 0, relationOut: 1, relationUnknown: 2}
	slices.SortStableFunc(machines, func(a, b Machine) int {
		return cmp.Compare(order[s.deviceRelation(a.Name).Kind], order[s.deviceRelation(b.Name).Kind])
	})
	right := make([]deviceEdge, len(machines))
	for i, m := range machines {
		right[i] = deviceEdge{s.deviceRelation(m.Name).Kind, m.State != "online"}
	}
	height := float32(max(1, len(left), len(right))*mapNodeStep - mapNodeGap)
	lane, center := float32(80), float32(145)
	if s.compact {
		lane, center = 42, 112
	}
	me := s.localName()
	wing := func(draw func()) {
		ui.Column(c).Grow(1).Basis(0).MinWidth(0).Gap(mapNodeGap).Children(draw)
	}
	ui.Row(c).FillWidth().AlignItems(ui.Center).Children(func() {
		wing(func() {
			if len(left) == 0 {
				muted(c, T("没有只能单向访问本机的机器"))
			}
			for _, v := range incoming {
				name, note := deviceVisitor(v)
				tile := deviceTile(c, "visitor-"+v.Token+"-"+v.IP, name).FillWidth().Height(mapNodeHeight).Padding(10, 12).Tooltip(note)
				tile.ContextMenu(func(m *ui.Menu) {
					if m.Item(T("管理访问权限")).Chosen() {
						s.goPage("access")
					}
					if m.Item(T("复制名称")).Chosen() {
						c.WriteClipboard(name)
						s.toast(T("已复制"))
					}
				})
				tile.Children(func() {
					ui.Text(c, name).FillWidth().SingleLine().FontWeight(600)
					ui.Text(c, note).FillWidth().SingleLine().FontSize(12).TextColor(c.Theme().TextMuted)
				})
				if tile.Clicked() {
					s.goPage("access")
				}
			}
		})
		deviceLane(c, left, true, lane, height)
		ui.Column(c).Width(center).Height(80).Gap(5).Padding(8).Center().Background(c.Theme().Accent.Alpha(.1)).Border(1, c.Theme().Accent).Radius(12).Children(func() {
			ui.Text(c, me).FillWidth().SingleLine().TextAlign(ui.Center).FontWeight(600).Tooltip(me)
			muted(c, T("本机"))
		})
		deviceLane(c, right, false, lane, height)
		wing(func() {
			if len(right) == 0 {
				muted(c, T("还没有机器"))
			}
			for _, m := range machines {
				s.mapNode(c, m)
			}
		})
	})
	mapLegend(c)
}

// mapLegend 用和图中一样的线条说明含义。
func mapLegend(c *ui.Context) {
	t := c.Theme()
	item := func(label string, color ui.Color, both, dash bool) {
		ui.Row(c).Gap(8).AlignItems(ui.Center).Children(func() {
			ui.Box(c).Size(34, 12).Draw(func(p *ui.Painter, r ui.Rect) {
				y, from, to := r.Y+r.H/2, r.X+1, r.X+r.W-1
				path := (&ui.Path{}).MoveTo(from, y).LineTo(to, y)
				if dash {
					p.StrokePath(path.Dash(0, 4, 4), 1.5, color)
					return
				}
				p.StrokePath(path, 1.5, color)
				p.StrokePath((&ui.Path{}).MoveTo(to-6, y-4).LineTo(to, y).LineTo(to-6, y+4), 1.5, color)
				if both {
					p.StrokePath((&ui.Path{}).MoveTo(from+6, y-4).LineTo(from, y).LineTo(from+6, y+4), 1.5, color)
				}
			})
			ui.Text(c, label).FontSize(12).TextColor(t.TextMuted).SingleLine()
		})
	}
	ui.Row(c).FillWidth().Gap(20).Wrap().Padding(8, 0).Children(func() {
		item(T("互相可访问"), t.Success, true, false)
		item(T("仅本机可访问它"), t.TextMuted, false, false)
		item(T("只能访问本机"), t.Warning, false, false)
		item(T("离线或还没有访问过"), t.TextMuted, false, true)
	})
}

func (s *nativeApp) deviceMenu(c *ui.Context, menu *ui.Menu, m Machine, r Relation) {
	if menu.Item(T("查看详情")).Chosen() {
		s.machineDrawer(m.Name)
	}
	if menu.Item(T("更新邀请")).Chosen() {
		s.addDialog(nil, m.Name)
	}
	if m.State == "online" && menu.Item(T("检查同步冲突")).Chosen() {
		s.deviceSync(m.Name)
	}
	if menu.Item(T("复制名称")).Chosen() {
		c.WriteClipboard(m.Name)
		s.toast(T("已复制"))
	}
	if menu.Item(T("复制地址")).Chosen() {
		c.WriteClipboard(m.Addr)
		s.toast(T("已复制"))
	}
	menu.Separator()
	if deviceUpgradeAvailable(m, s.overview.CLIVersion) && menu.Item(T("升级到 %s", s.overview.CLIVersion)).Chosen() {
		s.upgradeDevice(m)
	}
	if m.State == "online" {
		if m.RestrictedWorkspace == "" && menu.Item(T("重启服务")).Chosen() {
			s.restartDevice(m.Name)
		}
		if r.Kind == relationOut && menu.Item(T("邀请它访问本机")).Chosen() {
			s.inviteBack(cmp.Or(m.NodeName, m.Name))
		}
	} else if menu.Item(T("重新检查")).Chosen() {
		s.inspectDevice(m.Name)
	}
	menu.Separator()
	if menu.Item(T("移除")).Danger().Chosen() {
		s.removeDevice(m.Name)
	}
}

func (s *nativeApp) inspectDevice(name string) {
	var machine Machine
	s.run(func() error {
		result, err := s.d.Inspect(s.ctx, name)
		if err == nil {
			machine, _ = result["machine"].(Machine)
		}
		return err
	}, func() {
		for i, current := range s.machines {
			if current.Name == name && machine.Name == name && current.Fingerprint == machine.Fingerprint && current.CheckedAt <= machine.CheckedAt {
				s.machines[i] = machine
				break
			}
		}
		s.reload()
	})
}

func (s *nativeApp) upgradeDevices(machines []Machine) {
	names := make([]string, len(machines))
	for i, m := range machines {
		names[i] = m.Name
	}
	s.confirm(T("升级 %d 台机器？", len(names)), T("%s\n\n升级到 %s，每台的服务会重启几秒，正在执行的前台命令会中断。", strings.Join(names, ", "), s.overview.CLIVersion), T("升级"), false, func() {
		ok := 0
		var failed []string
		s.run(func() error {
			for _, name := range names {
				if err := s.ctx.Err(); err != nil {
					return err
				}
				if err := s.d.UpgradeMachine(s.ctx, name); err != nil {
					failed = append(failed, T("%s 升级失败\n%s", name, err.Error()))
				} else {
					ok++
				}
				_, _ = s.d.Inspect(s.ctx, name)
			}
			return nil
		}, func() {
			s.reload()
			result := T("已升级 %d 台机器", ok)
			if len(failed) == 0 {
				s.toast(result)
				return
			}
			s.dialog(result, func(c *ui.Context) {
				for _, msg := range failed {
					note(c, msg)
				}
			})
		})
	})
}

func (s *nativeApp) upgradeDevice(m Machine) {
	run := func() {
		s.toast(T("正在升级 %s…", m.Name))
		s.run(func() error { return s.d.UpgradeMachine(s.ctx, m.Name) }, func() {
			s.toast(T("%s 已升级", m.Name))
			s.inspectDevice(m.Name)
		})
	}
	if m.Jobs > 0 {
		s.confirm(T("%s 有 %d 个任务在运行", m.Name, m.Jobs), T("升级会重启对方的服务。后台任务通常会继续运行，正在执行的前台命令会中断。"), T("仍然升级"), false, run)
		return
	}
	s.confirm(T("升级 %s？", m.Name), T("升级到 %s，对方的服务会重启几秒，正在执行的前台命令会中断。", s.overview.CLIVersion), T("升级"), false, run)
}

func (s *nativeApp) restartDevice(name string) {
	s.confirm(T("重启 %s 的服务？", name), T("只重启 agent-cli-x，不重启电脑。正在执行的前台命令会中断。"), T("重启"), false, func() {
		s.toast(T("正在重启 %s 的服务…", name))
		s.run(func() error { return s.d.RestartMachine(s.ctx, name) }, func() {
			s.toast(T("%s 的服务已重启", name))
			s.inspectDevice(name)
		})
	})
}

func (s *nativeApp) removeDevice(name string) {
	s.confirm(T("移除 %s？", name), T("本机将忘记它的地址和令牌，需要重新邀请才能再连接。对方机器上的文件不受影响。"), T("移除"), true, func() {
		s.run(func() error { return s.d.RemoveMachine(s.ctx, name) }, func() {
			s.reload()
			s.toast(T("已移除 %s", name))
		})
	})
}

func (s *nativeApp) machineDrawer(name string) {
	find := func() (Machine, bool) {
		for _, m := range s.machines {
			if m.Name == name {
				return m, true
			}
		}
		return Machine{}, false
	}
	initial, found := find()
	if !found {
		return
	}
	remark := initial.Remark
	var info map[string]any
	var checked int64
	s.dialog(name, func(c *ui.Context) {
		m, ok := find()
		if !ok || m.Fingerprint != initial.Fingerprint {
			note(c, T("没有这台机器：%s", name))
			return
		}
		if info == nil || checked != m.CheckedAt {
			checked = m.CheckedAt
			info = map[string]any{}
			if m.State == "online" {
				_ = json.Unmarshal(m.Info, &info)
			}
		}
		relation := s.deviceRelation(name)
		row(c, func() {
			statusBadge(c, deviceStatus(m), deviceColor(c.Theme(), m))
			if m.CheckedAt > 0 {
				muted(c, T("%s 检查", time.UnixMilli(m.CheckedAt).Format("15:04:05")))
			}
			spacer(c)
			s.btn(c, "inspect-machine", T("重新检查"), "quiet", func() { s.inspectDevice(name) })
		})
		if m.Error != "" {
			note(c, m.Error)
		}
		if m.ErrorCode == "auth" || m.ErrorCode == "fingerprint" {
			label := T("重新授权")
			if m.ErrorCode == "fingerprint" {
				label = T("核对身份并重新配对")
			}
			s.btn(c, "repair-device", label, "primary", func() { s.addDialog(nil, name) })
		}
		field := func(key, value string) {
			if value == "" {
				return
			}
			ui.Row(c).FillWidth().Gap(8).AlignItems(ui.Start).Children(func() {
				ui.Text(c, key).Width(108).TextColor(c.Theme().TextMuted).FontSize(13)
				ui.Text(c, value).Grow(1).MinWidth(0).Selectable().FontSize(14)
			})
		}
		address := m.Addr
		if info["via_hub"] == true {
			address += " · " + T("经 Hub 中继")
		}
		field(T("地址"), address)
		if m.RestrictedWorkspace != "" {
			field(T("受限模式"), m.RestrictedWorkspace)
		}
		field(T("主机"), cmp.Or(str(info["hostname"]), m.Hostname, m.NodeName))
		field(T("系统"), strings.TrimSpace(deviceOS(m)+" "+m.Arch))
		field(T("版本"), m.Version)
		field(T("访问关系"), deviceRelationText(relation))
		field(T("命令行"), cmp.Or(str(info["shell"]), m.Shell))
		user := str(info["exec_user"])
		if info["exec_elevated"] == true {
			user += T("（管理员）")
		}
		field(T("运行身份"), user)
		folders := []string{}
		for _, v := range array(info["workspaces"]) {
			w := asMap(v)
			folders = append(folders, str(w["name"])+"  "+str(w["path"]))
		}
		field(T("目录"), strings.Join(folders, "\n"))
		tools := []string{}
		for _, v := range array(info["tools"]) {
			tools = append(tools, str(v))
		}
		field(T("开发工具"), strings.Join(tools, " · "))
		if problem := str(info["config_error"]); problem != "" {
			note(c, T("对方的配置文件有误，正以上一份可用配置运行。\n%s", problem))
		}
		line(c)
		s.field(c, "device-remark", T("备注"), T("例如：测试环境数据库"), &remark, false)
		row(c, func() {
			group(c, func() { muted(c, T("只保存在本机，AI 助手也能看到")) })
			s.btn(c, "save-device-remark", T("保存备注"), "", func() {
				value := strings.TrimSpace(remark)
				if len([]rune(value)) > 300 {
					s.fail(errf("备注不能超过 300 字"))
					return
				}
				s.run(func() error { return s.d.SetRemark(s.ctx, name, value) }, func() {
					s.reload()
					s.toast(T("备注已保存"))
				})
			})
		})
		line(c)
		ui.Row(c).FillWidth().Gap(8).Wrap().Children(func() {
			s.copy(c, "copy-device-name", T("复制名称"), m.Name)
			s.copy(c, "copy-device-address", T("复制地址"), m.Addr)
			s.btn(c, "replace-invite", T("更新邀请"), "", func() { s.addDialog(nil, m.Name) })
			if m.State == "online" {
				if relation.Kind == relationOut {
					s.btn(c, "invite-back", T("邀请它访问本机"), "", func() { s.inviteBack(cmp.Or(m.NodeName, m.Name)) })
				}
				s.btn(c, "device-sync", T("检查同步冲突"), "", func() { s.deviceSync(name) })
				if deviceUpgradeAvailable(m, s.overview.CLIVersion) {
					s.btn(c, "upgrade-device", T("升级到 %s", s.overview.CLIVersion), "primary", func() { s.upgradeDevice(m) })
				}
				if m.RestrictedWorkspace == "" {
					s.btn(c, "restart-device", T("重启服务"), "", func() { s.restartDevice(name) })
				}
			}
			s.btn(c, "remove-device", T("移除"), "danger", func() { s.removeDevice(name) })
		})
	})
	s.inspectDevice(name)
}

// CheckSync always obtains the source directory from a native file picker
// and runs the CLI's read-only pull preview. No destructive action is exposed.
func (s *nativeApp) deviceSync(name string) {
	var dest, checked string
	var plan map[string]any
	s.dialog(T("检查同步冲突"), func(c *ui.Context) {
		title(c, name)
		s.field(c, "sync-destination", T("对端目录"), "proj:src", &dest, false)
		muted(c, T("使用上次同步的相同路径。只发送文件清单和摘要，不写入或删除文件。"))
		if strings.TrimSpace(dest) != checked {
			plan = nil
		}
		if plan != nil {
			line(c)
			body(c, str(plan["local"]))
			denied, _ := plan["denied_count"].(float64)
			if denied > 0 {
				note(c, T("%d 项没有权限检查", int(denied)))
			}
			count, _ := plan["conflicts_count"].(float64)
			if count > 0 {
				note(c, T("%d 项冲突，请先手动合并，再重新检查。", int(count)))
				files := []string{}
				for _, file := range array(plan["conflicts"]) {
					files = append(files, str(file))
				}
				if len(files) > 0 {
					value := strings.Join(files, "\n")
					ui.Text(c, value).Selectable().FillWidth().FontSize(13)
					s.copy(c, "copy-conflicts", T("复制所列冲突"), value)
				}
				if omitted := int(count) - len(files); omitted > 0 {
					muted(c, T("还有 %d 项，处理上述冲突后重新检查。", omitted))
				}
			} else {
				body(c, T("未检测到冲突。没有同步记录时无法判断两侧是否都改过。"))
			}
		}
		row(c, func() {
			spacer(c)
			s.btn(c, "dismiss-sync", T("关闭"), "", s.closeDialog)
			s.btn(c, "check-sync", T("选择本机目录并检查"), "primary", func() {
				target := strings.TrimSpace(dest)
				if target == "" {
					s.fail(errf("请填写%s", T("对端目录")))
					return
				}
				plan = nil
				var result map[string]any
				s.run(func() error {
					raw, err := s.d.CheckSync(s.ctx, name, target)
					if err != nil || raw == nil {
						return err
					}
					data, err := json.Marshal(raw)
					if err != nil {
						return err
					}
					return json.Unmarshal(data, &result)
				}, func() { plan, checked = result, target })
			})
		})
	})
}
