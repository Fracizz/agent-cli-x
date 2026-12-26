// 页面逻辑。所有能力通过 window.mygo 调用 Go 服务 Desk。
import {
  h, put, icon, button, toast, fail, message, openLayer, layerOpen, layerHead, confirmBox,
  showMenu, segmented, toggle, field, empty, skeleton, clock, day, moment, when, duration, ago,
} from './ui.js'
import { lang, tr } from './i18n.js'

const call = (method, ...args) => window.mygo.call(`Desk.${method}`, ...args)
const $ = (id) => document.getElementById(id)

const state = {
  overview: null, machines: null, health: null, page: '', update: '',
  query: '', filter: 'all', layout: localStorage.getItem('acx.layout') ?? 'grid', relations: null, jobs: null, jobFilter: 'all', job: null, activity: null, actFilter: 'all',
}
let leave = null // 离开当前页面时的清理

const PAGES = {
  machines: { title: tr('机器'), draw: drawMachines },
  jobs: { title: tr('任务'), draw: drawJobs },
  activity: { title: tr('活动'), sub: tr('其他机器对本机做过的操作'), draw: drawActivity },
  access: { title: tr('访问权限'), sub: tr('谁能访问本机，能访问哪些目录'), draw: drawAccess },
  hub: { title: 'Hub', sub: tr('自动更新地址，跨网络加密中继'), draw: drawHub },
  health: { title: tr('健康'), sub: tr('本机能否被稳定访问'), draw: drawHealth },
  settings: { title: tr('设置'), draw: drawSettings },
}

// ---------- 框架 ----------

const online = () => (state.machines ?? []).filter((m) => m.state === 'online').length
const problems = () => (state.health?.checks ?? []).filter((c) => c.status === 'warn' || c.status === 'fail')

function drawNav() {
  const count = { machines: state.machines?.length ? `${online()}/${state.machines.length}` : '', health: problems().length || '' }
  put($('nav'), ...Object.entries(PAGES).map(([id, p]) => h('a', { href: `#${id}`, 'aria-current': id === state.page ? 'page' : undefined },
    icon(id), p.title, count[id] ? h('span', { class: `count ${id === 'health' ? 'warn' : ''}` }, String(count[id])) : null)))
  const self = state.overview?.self
  const serve = state.health?.checks?.find((c) => c.check === 'local serve')
  const text = !state.overview?.initialized ? tr('仅连接其他机器') : !serve ? tr('正在检查…') : serve.status === 'fail' ? tr('其他机器无法访问') : tr('可被访问')
  put($('foot'), 
    ...(state.update ? [button(tr('更新到 {0}', state.update), { kind: 'primary', ico: 'up', onclick: updateDialog })] : []),
    h('button', { type: 'button', class: 'self', title: tr('查看本机健康状况'), onclick: () => go('health') },
      h('span', { class: `dot ${!serve ? '' : serve.status}` }),
      h('div', null, h('div', { class: 'cut' }, self?.node_name ?? state.overview?.hostname ?? tr('本机')), h('small', null, text))))
}

function go(page) { if (location.hash === `#${page}`) route(); else location.hash = page }

function route() {
  let id = location.hash.slice(1)
  if (id === 'invite' || id === 'add') {
    history.replaceState(null, '', `#${state.page || 'machines'}`)
    if (!state.page) route()
    return id === 'invite' ? inviteDialog() : addDialog()
  }
  if (!PAGES[id]) id = 'machines'
  leave?.()
  leave = null
  state.page = id
  $('title').textContent = PAGES[id].title
  $('sub').textContent = PAGES[id].sub ?? ''
  put($('actions'))
  put($('view'))
  $('view').scrollTop = 0
  drawNav()
  PAGES[id].draw()
}

function drawBanner() {
  const o = state.overview
  let el = null
  if (o?.error && !o.cliPath) {
    el = h('div', { class: 'notice' }, icon('warn'), h('p', null, o.error))
  } else if (o?.outdated) {
    el = h('div', { class: 'notice' }, icon('warn'),
      h('p', null, tr('本机的 agent-cli-x 是 {0}，桌面版需要 {1}。更新时本机服务会重启几秒。', o.cliVersion || tr('未知版本'), o.appVersion)),
      button(tr('立即更新'), { kind: 'small', onclick: async () => { await call('UpdateCLI'); await loadOverview(); toast(tr('本机 agent-cli-x 已更新')); loadHealth(); route() } }))
  }
  put($('banner'), ...(el ? [el] : []))
}

async function loadOverview() {
  state.overview = await call('Overview')
  drawNav()
  drawBanner()
}
async function loadHealth() {
  if (!state.overview?.initialized) { state.health = null; return }
  try { state.health = await call('Health') } catch (e) { state.health = { checks: [{ check: 'config', status: 'fail', detail: message(e) }] } }
  drawNav()
  if (state.page === 'health') drawHealth()
}

// ---------- 机器 ----------

const OS = { windows: 'Windows', linux: 'Linux', macos: 'macOS' }
const osName = (m) => OS[m.os] ?? m.os ?? ''
const STATE = { online: tr('在线'), offline: tr('离线'), error: tr('无法访问'), unknown: tr('正在检查') }

function older(a, b) {
  const p = (v) => String(v).split('-')[0].split('.').map(Number)
  const [x, y] = [p(a), p(b)]
  for (let i = 0; i < 3; i++) if ((x[i] || 0) !== (y[i] || 0)) return (x[i] || 0) < (y[i] || 0)
  return false
}
const canUpgrade = (m) => m.state === 'online' && m.version && older(m.version, state.overview.cliVersion)

// 未命名邀请保留独立的令牌标识。IP 和电脑名只用于显示。
const unnamed = (name) => /^acx-guest-[0-9a-f]{16}$/.test(name)
const inviteName = (t) => unnamed(t.name) ? t.ip || t.hostname || tr('等待连接 · {0}', t.name.slice(-4)) : t.name
const hostPart = (addr) => /^\[([^\]]+)\]/.exec(addr)?.[1] ?? (/^[^:]+:\d+$/.test(addr) ? addr.split(':')[0] : addr)
// CLI 的机器名不允许冒号，IPv6 用合法别名登记，卡片仍显示原始地址。
const addressAlias = (host) => host.includes(':') ? 'ip6-' + host.replace(/[:%]/g, '-') : host
const addressNamed = (m) => m.name === addressAlias(hostPart(m.addr))
const machineTitle = (m) => addressNamed(m) ? hostPart(m.addr) : m.name
const machineDetail = (m) => addressNamed(m) ? m.hostname || m.nodeName || m.addr : m.addr

const REL = { both: tr('双向'), out: tr('仅本机访问它') }
const relation = (name) => state.relations?.machines.find((r) => r.machine === name)
const relPill = (r) => r && REL[r.kind] && h('span', { class: `pill ${r.kind === 'both' ? 'ok' : ''}`, title: relText(r) }, icon(r.kind), REL[r.kind])
function relText(r) {
  if (!r) return ''
  if (r.kind === 'both' && unnamed(r.token)) return tr('双向') + (r.guess ? tr('（根据访问记录推断）') : '')
  if (r.kind === 'both') return tr('双向：它也可以访问本机，使用令牌 {0}{1}', r.token === 'default' ? tr('“默认令牌”') : r.token, r.guess ? tr('（根据访问记录推断）') : '')
  if (r.kind === 'out') return r.stale ? tr('单向：本机可以访问它。它登记过本机，但令牌已失效') : tr('单向：本机可以访问它，它不能访问本机')
  return tr('本机可以访问它；它能否访问本机还不能确认，需要对方在线且版本不低于 0.0.28')
}

// 状态变化时一批机器会陆续更新，合并成一次查询
let relTimer = 0
function loadRelations() {
  clearTimeout(relTimer)
  relTimer = setTimeout(async () => {
    try { state.relations = await call('Relations') } catch { return }
    if (state.page === 'machines') drawMachines()
    if (state.relations.incoming.some((v) => unnamed(v.token) && !v.ip)) {
      relTimer = setTimeout(() => { if (!document.hidden && state.page === 'machines') loadRelations() }, 15000)
    }
  }, 300)
}

function machineCard(m) {
  return h('button', { type: 'button', class: `machine ${m.state}`, onclick: () => machineDrawer(m.name), oncontextmenu: (e) => machineMenu(e, m.name) },
    h('div', { class: 'head' }, h('span', { class: `dot ${m.state}`, title: STATE[m.state] }), h('strong', { class: 'cut grow' }, machineTitle(m)),
      m.jobs > 0 && h('span', { class: 'pill ok' }, tr('{0} 个任务', m.jobs))),
    h('div', { class: 'addr mono cut', title: m.addr }, machineDetail(m)),
    m.remark && h('div', { class: 'cut', title: m.remark }, m.remark),
    h('div', { class: 'meta' }, m.os && h('span', { class: 'pill' }, osName(m)),
      m.state === 'online' ? h('span', { class: `pill ${canUpgrade(m) ? 'warn' : ''}` }, canUpgrade(m) ? tr('{0} 可升级', m.version) : m.version)
        : h('span', { class: `pill ${m.state === 'error' ? 'bad' : ''}` }, STATE[m.state]), relPill(relation(m.name))))
}

const RANK = { online: 0, unknown: 1, error: 1, offline: 2 }
function drawMachines() {
  if (state.page !== 'machines') return
  const all = state.machines
  put($('actions'), 
    button('', { ico: 'refresh', title: tr('刷新'), onclick: async () => { state.machines = await call('Refresh'); loadRelations(); drawMachines() } }),
    button(tr('邀请访问本机'), { ico: 'share', onclick: () => inviteDialog() }),
    button(tr('添加机器'), { kind: 'primary', ico: 'plus', onclick: () => addDialog() }))
  $('sub').textContent = all?.length ? tr('{0} 台在线，共 {1} 台', online(), all.length) : ''
  drawNav()
  if (!all) return put($('view'), h('div', { class: 'grid' }, skeleton(6, 'card')))
  if (!all.length && !state.relations?.incoming?.length) {
    return put($('view'), empty('machines', tr('还没有机器'), tr('在另一台电脑上打开 agent-cli-x，点“邀请访问本机”，把生成的命令发过来，粘贴到这里即可。'),
      button(tr('添加机器'), { kind: 'primary', ico: 'plus', onclick: () => addDialog() }), button(tr('邀请访问本机'), { ico: 'share', onclick: () => inviteDialog() })))
  }
  if (state.layout === 'map') return drawMap()
  let grid = $('view').querySelector('.grid.machines')
  if (!grid) {
    const input = h('input', { type: 'search', id: 'search', placeholder: tr('搜索名称、地址、备注'), value: state.query, 'aria-label': tr('搜索机器'), oninput: () => { state.query = input.value; fill() } })
    put($('view'), 
      h('div', { class: 'toolbar' }, h('div', { class: 'search' }, icon('search'), input),
        segmented([['all', tr('全部')], ['online', tr('在线')], ['offline', tr('离线')]], state.filter, (v) => { state.filter = v; fill() }, tr('按状态筛选')),
        h('div', { class: 'end row' }, h('span', { id: 'bulk' }), layoutSwitch())),
      grid = h('div', { class: 'grid machines' }), h('div', { id: 'incoming' }))
  }
  function fill() {
    const terms = state.query.toLowerCase().split(/\s+/).filter(Boolean)
    const list = state.machines.filter((m) => (state.filter === 'all' || (m.state === 'online') === (state.filter === 'online'))
      && terms.every((t) => [m.name, m.addr, m.hostname, m.nodeName, m.remark, osName(m)].join(' ').toLowerCase().includes(t)))
      .sort((a, b) => RANK[a.state] - RANK[b.state] || a.name.localeCompare(b.name))
    // 刷新时保留键盘焦点
    const focus = [...grid.children].indexOf(document.activeElement)
    put(grid, ...list.map(machineCard))
    if (focus >= 0) grid.children[Math.min(focus, list.length - 1)]?.focus()
    if (!list.length && state.machines.length) put(grid, h('p', { class: 'muted' }, tr('没有符合条件的机器')))
    const stale = state.machines.filter(canUpgrade)
    put($('bulk'), ...(stale.length > 1 ? [button(tr('全部升级（{0} 台）', stale.length), { kind: 'small', ico: 'up', onclick: () => upgradeAll(stale) })] : []))
  }
  fill()
  const inc = state.relations?.incoming ?? []
  put($('incoming'), inc.length > 0 && [section(tr('只能访问本机'), tr('它们可以访问本机，但不在你的机器列表里')),
    h('div', { class: 'panel' }, inc.map((v) => item('in', visitorName(v), visitorNote(v), button(tr('管理'), { kind: 'small quiet', onclick: () => go('access') }))))])
}

const visitorName = (v) => v.token === 'default' ? v.ip : inviteName({ ...v, name: v.token })
const visitorNote = (v) => [v.token === 'default' ? tr('使用默认令牌') : unnamed(v.token) ? v.hostname : v.ip, v.last ? tr('{0} 访问过', when(v.last)) : tr('还没有访问过'), v.expires && tr('{0} 到期', when(v.expires))].filter(Boolean).join(tr('，'))
const visitorMenu = (e, v) => showMenu(e, [
  { text: tr('管理访问权限'), ico: 'access', run: () => go('access') },
  { text: tr('复制名称'), ico: 'copy', run: () => copyText(visitorName(v)) },
])
const layoutSwitch = () => segmented([['grid', tr('列表')], ['map', tr('关系图')]], state.layout, (v) => {
  state.layout = v
  localStorage.setItem('acx.layout', v)
  put($('view'))
  drawMachines()
}, tr('显示方式'))

// 关系图：本机在中间，左边是只能访问本机的，右边是本机能访问的；线的箭头表示谁能访问谁。
let mapWatch = null
function drawMap() {
  const dot = (m) => h('span', { class: `dot ${m.state}`, title: STATE[m.state] })
  const links = []
  const node = (kind, dim, el) => { links.push({ kind, dim, el }); return el }
  const groups = [['both', tr('双向')], ['out', tr('仅本机可以访问')], ['unknown', tr('反向未确认')]]
  const right = groups.flatMap(([kind, title]) => {
    const list = state.machines.filter((m) => (relation(m.name)?.kind ?? 'unknown') === kind).sort((a, b) => RANK[a.state] - RANK[b.state] || a.name.localeCompare(b.name))
    return list.length ? [h('h4', null, tr('{0}（{1}）', title, list.length)), ...list.map((m) => node(kind, m.state !== 'online', h('button', { type: 'button', class: 'node', title: relText(relation(m.name)), onclick: () => machineDrawer(m.name), oncontextmenu: (e) => machineMenu(e, m.name) },
      h('div', null, dot(m), h('strong', { class: 'cut' }, machineTitle(m))), h('small', { class: 'cut' }, addressNamed(m) ? machineDetail(m) : m.remark || m.addr))))] : []
  })
  const inc = state.relations?.incoming ?? []
  const left = inc.length ? [h('h4', null, tr('只能访问本机（{0}）', inc.length)), ...inc.map((v) => node('in', !v.last, h('button', { type: 'button', class: 'node', title: visitorNote(v), onclick: () => go('access'), oncontextmenu: (e) => visitorMenu(e, v) },
    h('div', null, h('strong', { class: 'cut' }, visitorName(v))), h('small', { class: 'cut' }, visitorNote(v)))))] : [h('small', { class: 'muted' }, tr('没有只能单向访问本机的机器'))]
  const me = h('div', { class: 'node me' }, h('img', { src: 'logo.png', width: 36, height: 36, alt: '' }), h('strong', null, state.overview.self?.node_name ?? state.overview.hostname), h('small', null, tr('本机')))
  const ns = 'http://www.w3.org/2000/svg', svg = document.createElementNS(ns, 'svg')
  svg.setAttribute('aria-hidden', 'true')
  const map = h('div', { class: 'map' }, svg, h('div', { class: 'col' }, left), me, h('div', { class: 'col' }, right))
  const top = $('view').scrollTop
  put($('view'), h('div', { class: 'toolbar' }, h('span', { class: 'muted' }, tr('箭头指向被访问的一方')), h('div', { class: 'end' }, layoutSwitch())), map,
    h('div', { class: 'legend' }, h('span', { class: 'both' }, icon('both'), tr('双向')), h('span', null, icon('out'), tr('仅本机可以访问')), h('span', { class: 'in' }, icon('in'), tr('只能访问本机')), h('span', null, tr('虚线：当前离线或还没有访问过'))))
  $('view').scrollTop = top
  const line = (d, cls) => { const p = document.createElementNS(ns, 'path'); p.setAttribute('d', d); p.setAttribute('class', cls); return p }
  const draw = () => {
    const o = map.getBoundingClientRect(), c = me.getBoundingClientRect()
    // 本机一侧的端点均匀分布，箭头不互相重叠
    const total = { 1: links.filter((l) => l.kind !== 'in').length, [-1]: links.filter((l) => l.kind === 'in').length }, nth = { 1: 0, [-1]: 0 }
    svg.replaceChildren(...links.flatMap(({ kind, dim, el }) => {
      const r = el.getBoundingClientRect(), side = kind === 'in' ? -1 : 1
      const gap = Math.min(16, c.height * .86 / Math.max(1, total[side] - 1))
      const x1 = (side > 0 ? c.right : c.left) - o.left + side * 4, x2 = (side > 0 ? r.left : r.right) - o.left - side * 4
      const y2 = r.top + r.height / 2 - o.top, mid = c.top + c.height / 2 - o.top
      const y1 = mid + (nth[side]++ - (total[side] - 1) / 2) * gap, bend = (x2 - x1) * .5
      const cls = `link ${kind === 'unknown' ? 'out' : kind} ${dim ? 'dim' : ''}`, head = cls.replace('dim', '')
      const arrow = (x, y, dir) => line(`M${x - dir * 7} ${y - 5}L${x} ${y}L${x - dir * 7} ${y + 5}`, head)
      return [line(`M${x1} ${y1}C${x1 + bend} ${y1} ${x2 - bend} ${y2} ${x2} ${y2}`, cls),
        kind !== 'in' && arrow(x2, y2, side), (kind === 'both' || kind === 'in') && arrow(x1, y1, -side)].filter(Boolean)
    }))
  }
  mapWatch?.disconnect()
  mapWatch = new ResizeObserver(draw)
  mapWatch.observe(map)
  leave = () => { mapWatch?.disconnect(); mapWatch = null }
}

async function upgradeAll(list) {
  if (!await confirmBox({ title: tr('升级 {0} 台机器？', list.length), text: tr('{0}\n\n升级到 {1}，每台的服务会重启几秒，正在执行的前台命令会中断。', list.map((m) => m.name).join(tr('、')), state.overview.cliVersion), action: tr('升级') })) return
  let ok = 0
  for (const m of list) {
    try { await call('UpgradeMachine', m.name); ok++ } catch (e) { toast(tr('{0} 升级失败\n{1}', m.name, message(e)), { kind: 'bad' }) }
    call('Inspect', m.name).catch(() => {})
  }
  if (ok) toast(tr('已升级 {0} 台机器', ok))
}

// 单台机器的操作，详情抽屉和右键菜单共用；用户取消时返回 false。
async function working(text, fn) {
  const done = toast(text, { kind: 'work' })
  try { return await fn() } finally { done() }
}
async function upgradeMachine(name) {
  const m = state.machines.find((x) => x.name === name)
  if (m?.jobs > 0 && !await confirmBox({ title: tr('{0} 有 {1} 个任务在运行', name, m.jobs), text: tr('升级会重启对方的服务。后台任务通常会继续运行，正在执行的前台命令会中断。'), action: tr('仍然升级') })) return false
  await working(tr('正在升级 {0}…', name), () => call('UpgradeMachine', name))
  toast(tr('{0} 已升级', name))
  return true
}
async function restartMachine(name) {
  if (!await confirmBox({ title: tr('重启 {0} 的服务？', name), text: tr('只重启 agent-cli-x，不重启电脑。正在执行的前台命令会中断。'), action: tr('重启') })) return false
  await working(tr('正在重启 {0} 的服务…', name), () => call('RestartMachine', name))
  toast(tr('{0} 的服务已重启', name))
  return true
}
async function removeMachine(name) {
  if (!await confirmBox({ title: tr('移除 {0}？', name), text: tr('本机将忘记它的地址和令牌，需要重新邀请才能再连接。对方机器上的文件不受影响。'), action: tr('移除'), danger: true })) return false
  await call('RemoveMachine', name)
  await reloadMachines()
  toast(tr('已移除 {0}', name))
  return true
}
const copyText = async (text) => { await call('Copy', text); toast(tr('已复制')) }

function machineMenu(e, name) {
  const m = state.machines.find((x) => x.name === name)
  const recheck = () => call('Inspect', name)
  showMenu(e, [
    { text: tr('查看详情'), ico: 'machines', run: () => machineDrawer(name) },
    { text: tr('更新邀请'), ico: 'access', run: () => addDialog(null, m) },
    m.state === 'online' && { text: tr('检查同步冲突'), ico: 'folder', run: () => syncDialog(name) },
    { text: tr('复制名称'), ico: 'copy', run: () => copyText(name) },
    { text: tr('复制地址'), ico: 'copy', run: () => copyText(m.addr) },
    null,
    canUpgrade(m) && { text: tr('升级到 {0}', state.overview.cliVersion), ico: 'up', run: async () => { if (await upgradeMachine(name)) await recheck() } },
    m.state === 'online' && { text: tr('重启服务'), ico: 'refresh', run: async () => { if (await restartMachine(name)) await recheck() } },
    m.state !== 'online' && { text: tr('重新检查'), ico: 'refresh', run: recheck },
    m.state === 'online' && relation(name)?.kind === 'out' && { text: tr('邀请它访问本机'), ico: 'share', run: () => inviteBack(m.nodeName || name) },
    null,
    { text: tr('移除'), ico: 'trash', danger: true, run: () => removeMachine(name) },
  ])
}

function machineDrawer(name) {
  const find = () => state.machines?.find((m) => m.name === name)
  if (!find()) return
  openLayer('drawer', name, (layer) => {
    const body = h('div', { class: 'layer-body' }), foot = h('footer', { class: 'layer-foot' })
    let info = null
    const row = (k, v) => v ? [h('dt', null, k), h('dd', null, v)] : []
    const draw = () => {
      const m = find()
      if (!m) return
      const remark = h('input', { type: 'text', value: m.remark, maxLength: 300, placeholder: tr('例如：测试环境数据库') })
      remark.addEventListener('change', async () => {
        try { await call('SetRemark', name, remark.value); await reloadMachines(); toast(tr('备注已保存')) } catch (e) { fail(e) }
      })
      put(body, 
        h('div', { class: 'row' }, h('span', { class: `dot ${m.state}` }), STATE[m.state], m.checkedAt > 0 && h('span', { class: 'muted' }, tr('{0} 检查', clock(m.checkedAt)))),
        m.error && h('div', { class: 'callout bad' }, m.error),
        ['auth', 'fingerprint'].includes(m.errorCode) && button(m.errorCode === 'auth' ? tr('重新授权') : tr('核对身份并重新配对'), {
          ico: 'access', onclick: () => { layer.close(); addDialog(null, m) },
        }),
        h('dl', { class: 'facts' },
          row(tr('地址'), h('span', { class: 'mono' }, m.addr, info?.via_hub && h('span', { class: 'pill' }, tr('经 Hub 中继')))), row(tr('主机'), info?.hostname ?? m.nodeName),
          row(tr('系统'), [osName(m), m.arch].filter(Boolean).join(' ')), row(tr('版本'), m.version), row(tr('访问关系'), state.relations && relText(relation(m.name))), row(tr('命令行'), info?.shell ?? m.shell),
          row(tr('运行身份'), info && `${info.exec_user}${info.exec_elevated ? tr('（管理员）') : ''}`),
          row(tr('目录'), info?.workspaces?.length && info.workspaces.map((w) => h('div', { class: 'mono' }, `${w.name}  ${w.path}`))),
          row(tr('开发工具'), info?.tools?.length && h('div', { class: 'chips' }, info.tools.map((t) => h('span', { class: 'pill' }, t))))),
        info?.config_error && h('div', { class: 'callout bad' }, tr('对方的配置文件有误，正以上一份可用配置运行。\n{0}', info.config_error)),
        field(tr('备注'), remark, tr('只保存在本机，AI 助手也能看到')))
      put(foot, 
        ...(canUpgrade(m) ? [button(tr('升级到 {0}', state.overview.cliVersion), { kind: 'primary', ico: 'up', onclick: async () => { if (await upgradeMachine(name)) await load() } })] : []),
        ...(m.state === 'online' && relation(name)?.kind === 'out' ? [button(tr('邀请它访问本机'), { ico: 'share', onclick: () => { layer.close(); inviteBack(m.nodeName || name) } })] : []),
        ...(m.state === 'online' ? [button(tr('重启服务'), { ico: 'refresh', onclick: async () => { if (await restartMachine(name)) await load() } })]
          : [button(tr('重新检查'), { ico: 'refresh', onclick: load })]),
        button('', { kind: 'quiet', ico: 'trash', title: tr('移除'), onclick: async () => { if (await removeMachine(name)) layer.close() } }))
    }
    const load = async () => {
      const r = await call('Inspect', name)
      info = r.machine.state === 'online' ? r.info : null
      merge(r.machine)
      draw()
    }
    draw()
    load().catch(fail)
    return [layerHead(name, layer), body, foot]
  })
}

function merge(m) {
  const i = state.machines?.findIndex((x) => x.name === m.name) ?? -1
  if (i < 0) return
  state.machines[i] = m
  loadRelations()
  if (state.page === 'machines') drawMachines(); else drawNav()
}
async function reloadMachines() {
  state.machines = await call('Machines')
  loadRelations()
  if (state.page === 'machines') { put($('view')); drawMachines() } else drawNav()
}

// ---------- 配对 ----------

// 同一指纹可能有多个别名。无法唯一定位时，必须从目标机器发起更新。
function pairingTarget(p) {
  const matches = (state.machines ?? []).filter((m) => p.fingerprint && m.fingerprint.toLowerCase() === p.fingerprint)
  return matches.length === 1 ? matches[0] : matches.find((m) => m.name === p.name)
}

function addDialog(found, target) {
  dismissPairOffer?.()
  const title = target ? tr('更新 {0} 的邀请', target.name) : tr('添加机器')
  openLayer('dialog', title, (layer) => {
    const text = h('textarea', { rows: 3, placeholder: tr('agent-cli-x peer add …'), spellcheck: false, 'data-focus': '' })
    const detail = h('div', { class: 'layer-body' }), foot = h('footer', { class: 'layer-foot' })
    const cancel = button(tr('取消'), { onclick: layer.close })
    let revision = 0
    const show = (p, fromAddress = false) => {
      const id = ++revision
      put(foot, cancel)
      if (!p) {
        put(detail, text.value.trim() && h('div', { class: 'callout warn' }, tr('没有认出配对命令。请完整复制对方给的那一行，它以 agent-cli-x peer add 开头。')))
        return
      }
      if (!p.fingerprint) {
        put(detail, h('span', { class: 'muted' }, tr('命令里没有指纹')), button(tr('读取对方的指纹'), { onclick: async () => {
          const fingerprint = await call('SeenFingerprint', p)
          if (id === revision) show({ ...p, fingerprint }, true)
        } }))
        return
      }
      const old = target ?? pairingTarget(p)
      const changed = old && old.fingerprint.toLowerCase() !== p.fingerprint
      const fallback = p.addr === 'hub://' ? p.name : addressAlias(hostPart(p.addr))
      const relay = h('input', { type: 'checkbox' })
      const name = h('input', { type: 'text', placeholder: fallback, maxLength: 64 })
      const remark = h('input', { type: 'text', maxLength: 300, placeholder: tr('可选，例如：测试环境数据库') })
      const submit = button(changed ? tr('替换并重新配对') : old ? tr('更新邀请') : tr('连接并添加'), {
        kind: changed ? 'danger' : 'primary', disabled: changed || fromAddress, onclick: async () => {
          const alias = old?.name ?? (name.value.trim() || fallback)
          text.disabled = name.disabled = remark.disabled = true
          try {
            await call('AddMachine', { ...p, name: alias, addr: relay.checked ? 'hub://' : p.addr }, remark.value, old?.fingerprint ?? '')
          } finally { text.disabled = name.disabled = remark.disabled = false }
          layer.close()
          await reloadMachines()
          const r = await call('Inspect', alias)
          const invite = r.machine.state === 'online' && (!state.overview.initialized || r.info?.reverse?.access === false)
          dismissPairOffer = toast(old ? tr('已更新 {0} 的邀请', alias) : tr('已添加 {0}', alias), invite ? {
            action: tr('邀请它访问本机'), onaction: () => inviteBack(r.machine.nodeName || alias), ms: 10000,
          } : {})
        },
      })
      const verified = h('input', { type: 'checkbox', onchange: () => { submit.disabled = !verified.checked } })
      put(detail,
        old ? h('div', { class: 'callout' }, tr('更新 {0} 的连接，保留名称和备注。', old.name)) : field(tr('名称（可选）'), name, tr('留空使用对端 IP，配对时会告知对方本机电脑名。')),
        changed && h('div', { class: 'callout warn' }, tr('机器身份已变化。请和对方核对新指纹，无法确认时请取消。')),
        h('dl', { class: 'facts' },
          h('dt', null, tr('地址')), h('dd', { class: 'mono' }, p.addr),
          changed && [h('dt', null, tr('原指纹')), h('dd', { class: 'mono' }, old.fingerprint)],
          h('dt', null, changed ? tr('新指纹') : tr('指纹')), h('dd', { class: 'mono' }, p.fingerprint)),
        (changed || fromAddress) && h('label', { class: 'check' }, verified, h('span', null, tr('我已和对方核对，指纹一致'), h('small', null, tr('对方可在“健康”页看到自己的指纹')))),
        p.addr !== 'hub://' && h('label', { class: 'check' }, relay, h('span', null, tr('仅通过 Hub 连接'), h('small', null, tr('双方需加入同一 Hub，对方需开启中继。')))),
        !old && field(tr('备注'), remark))
      put(foot, cancel, submit)
    }
    text.addEventListener('input', async () => {
      const id = ++revision
      put(detail); put(foot, cancel)
      try {
        const p = await call('ParsePairing', text.value)
        if (id === revision) show(p)
      } catch (e) { if (id === revision) fail(e) }
    })
    const fill = (p) => {
      text.value = ['agent-cli-x peer add', p.name, p.addr, '--token', p.token, ...(p.fingerprint ? ['--fingerprint', p.fingerprint] : [])].join(' ')
      show(p)
    }
    show(null)
    const initial = revision
    if (found) fill(found)
    else call('ClipboardPairing').then((p) => {
      if (p && revision === initial && !isMine(p) && (!target || target.fingerprint.toLowerCase() === p.fingerprint)) fill(p)
    }).catch(() => {})
    return [layerHead(title, layer, tr('粘贴对方“邀请访问本机”生成的命令')), h('div', { class: 'layer-body' }, text), detail, foot]
  })
}

const isMine = (p) => p.fingerprint && p.fingerprint === state.overview?.self?.fingerprint?.toLowerCase()

// 仅提示新机器或授权失效的机器，不在后台更改连接。
let dismissPairOffer
let offered = ''
async function offerClipboard() {
  if (layerOpen() || !state.machines || document.querySelector('.welcome')) return
  const p = await call('ClipboardPairing').catch(() => null)
  if (!p) {
    const j = await call('ClipboardHub').catch(() => null)
    if (!j || j.key === offered || (await call('Hub')).joined) return
    offered = j.key
    return toast(tr('剪贴板里有 Hub 的加入命令'), { kind: 'info', action: tr('加入'), onaction: () => joinHubDialog(j), ms: 12000 })
  }
  if (!p.fingerprint || p.token === offered || isMine(p) || layerOpen()) return
  const old = pairingTarget(p)
  if (old && old.errorCode !== 'auth') return
  offered = p.token
  dismissPairOffer?.()
  dismissPairOffer = toast(tr('剪贴板里有 {0} 的配对命令', old?.name ?? p.name), { kind: 'info', action: old ? tr('重新授权') : tr('添加'), onaction: () => addDialog(p, old), ms: 12000 })
}

async function inviteBack(who) {
  if (!state.overview.initialized) return welcome(true, () => inviteBack(who))
  // 临时授权到期后仍占用原名称，转到显式重新签发，避免重复创建失败。
  const tokens = await call('Tokens').catch(() => [])
  const expired = tokens.find((t) => t.name === who && t.expired)
  inviteDialog(who, expired)
}

function inviteDialog(who, renewal) {
  dismissPairOffer?.()
  if (!state.overview?.initialized) return welcome(true, () => inviteDialog(who))
  const title = renewal ? tr('重新邀请 {0}', inviteName(renewal)) : tr('邀请访问本机')
  openLayer('dialog', title, (layer) => {
    const name = h('input', { type: 'text', value: renewal?.name ?? '', placeholder: typeof who === 'string' ? who : tr('留空使用对方 IP'), 'data-focus': '' })
    const relay = h('input', { type: 'checkbox', checked: renewal ? renewal.no_relay : true, disabled: !!renewal })
    let hours = renewal && !renewal.expires ? 0 : 4
    const periods = [[4, tr('4 小时')], [8, tr('8 小时')]]
    if (!renewal) periods.push([0, tr('长期')])
    const hint = h('small', { class: 'muted' })
    const setHint = () => { hint.textContent = hours ? tr('到期自动失效。如果没有其他长期访问者，本机服务届时也会一起停止。') : tr('一直有效，可随时在“访问权限”中撤销。') }
    setHint()
    const body = h('div', { class: 'layer-body' },
      renewal ? h('div', { class: 'callout warn' }, tr('生成后旧邀请会在几秒内失效。保留原访问限制，请将新邀请私下发给对方。'))
        : field(tr('给谁用（可选）'), name, tr('留空后，连接时自动显示对方 IP 和电脑名。')),
      renewal && !hours ? hint : h('div', { class: 'field' }, h('span', null, tr('有效期')), h('div', null, segmented(periods, hours, (v) => { hours = v; setHint() }, tr('有效期'))), hint),
      h('label', { class: 'check' }, relay, h('span', null, tr('不允许借道本机访问其他机器'), h('small', null, tr('对方在本机执行命令时，不能使用本机保存的其他机器的令牌')))),
      h('div', { class: 'callout warn' }, tr('对方可以用你的身份在本机执行命令，请只邀请信任的人。')))
    const foot = h('footer', { class: 'layer-foot' }, button(tr('取消'), { onclick: layer.close }),
      button(renewal ? tr('生成新邀请') : tr('生成邀请'), { kind: renewal ? 'danger' : 'primary', onclick: async () => {
        const r = await call('Invite', name.value.trim(), hours, relay.checked, !!renewal)
        offered = r.token
        const parts = r.pair_command
        let cmd = parts
        const code = h('code', { class: 'code' }, cmd)
        const status = h('div', { class: 'row' })
        const service = h('div', { class: 'service-check' })
        const addr = /peer add \S+ (\S+?):(\d+) /.exec(parts)
        const ips = [addr?.[1], ...(r.other_ips ?? [])].filter(Boolean)
        put(body, 
          status, code, service,
          ips.length > 1 && h('div', { class: 'field' }, h('span', null, tr('对方连不上时，换一个本机地址')),
            h('div', null, segmented(ips.map((ip) => [ip, ip]), ips[0], async (ip) => {
              cmd = parts.replace(` ${addr[1]}:`, ` ${ip}:`); code.textContent = cmd; await call('Copy', cmd); toast(tr('已复制新的命令'))
            }, tr('本机地址')))),
          h('div', { class: 'callout' }, tr('命令里含有令牌，只显示这一次，请私下发送。{0}', r.expires ? tr('{0} 失效。', when(r.expires)) : '')))
        put(foot, button(tr('再次复制'), { ico: 'copy', onclick: async () => { await call('Copy', cmd); toast(tr('已复制')) } }), button(tr('完成'), { kind: 'primary', onclick: layer.close }))
        if (state.page === 'access') drawAccess()
        loadRelations()
        // 令牌只返回一次。先呈现邀请，再尝试复制和启动服务，失败时仍能重试。
        await call('Copy', cmd).then(() => put(status, h('span', { class: 'pill ok' }, tr('已复制')), tr('把下面这行发给对方，在对方的 agent-cli-x 里点“添加机器”。'))).catch(fail)
        if (r.serve === 'not_running') {
          const start = async () => {
            try {
              await call('Fix', ['local serve'])
              put(service)
            } catch (e) {
              put(service, h('div', { class: 'callout bad' }, message(e)), button(tr('重新启动本机服务'), { onclick: start }))
            } finally { await loadHealth() }
          }
          await start()
        } else loadHealth()
      } }))
    return [layerHead(title, layer), body, foot]
  })
}

// 复用上次同步的目录进行只读检查。--force 会覆盖整个目录，不能当作单文件冲突处理。
function syncDialog(peer) {
  const title = tr('检查同步冲突')
  openLayer('dialog', title, (layer) => {
    const result = h('div', { class: 'sync-check' })
    const dest = h('input', { type: 'text', placeholder: 'proj:src', 'data-focus': '', oninput: () => put(result) })
    const check = button(tr('选择本机目录并检查'), { kind: 'primary', onclick: async () => {
      if (!dest.value.trim()) return dest.focus()
      put(result)
      dest.disabled = true
      let plan
      try { plan = await call('CheckSync', peer, dest.value.trim()) } finally { dest.disabled = false }
      if (!plan) return
      const files = plan.conflicts ?? []
      const omitted = plan.conflicts_count - files.length
      put(result, h('p', { class: 'mono' }, plan.local),
        plan.denied_count > 0 && h('p', { class: 'callout warn' }, tr('{0} 项没有权限检查', plan.denied_count)),
        plan.conflicts_count ? [
          h('p', { class: 'callout warn' }, tr('{0} 项冲突，请先手动合并，再重新检查。', plan.conflicts_count)),
          h('div', { class: 'code' }, files.map((file) => h('div', null, file))),
          omitted > 0 && h('small', null, tr('还有 {0} 项，处理上述冲突后重新检查。', omitted)),
          button(tr('复制所列冲突'), { kind: 'small', onclick: () => copyText(files.join('\n')) }),
        ] : h('p', { class: 'callout' }, tr('未检测到冲突。没有同步记录时无法判断两侧是否都改过。')))
    } })
    return [layerHead(title, layer, peer), h('div', { class: 'layer-body' },
      field(tr('对端目录'), dest, tr('使用上次同步的相同路径。只发送文件清单和摘要，不写入或删除文件。')), result),
    h('footer', { class: 'layer-foot' }, button(tr('关闭'), { onclick: layer.close }), check)]
  })
}

// ---------- 任务 ----------

const jobState = (j) => j.status === 'running' ? [tr('运行中'), 'ok'] : j.status === 'killed' ? [tr('已终止'), ''] : j.status === 'lost' ? [tr('已消失'), 'bad']
  : j.code === 0 ? [tr('完成'), ''] : j.code === null || j.code === undefined ? [tr('失败'), 'bad'] : [tr('失败 {0}', j.code), 'bad']
const jobKey = (j) => `${j.peer}/${j.id}`

function drawJobs() {
  const list = h('div', { class: 'scroll' }), side = h('div', { class: 'panel' })
  let channel = null, timer = 0, gone = false
  const stopLog = () => { channel?.close(); channel = null }

  const fill = () => {
    const jobs = (state.jobs?.jobs ?? []).filter((j) => state.jobFilter === 'all' || (state.jobFilter === 'running' ? j.status === 'running' : jobState(j)[1] === 'bad'))
    const top = list.scrollTop
    if (!state.jobs) put(list, h('div', { class: 'layer-body' }, skeleton(6, 'line')))
    else if (!jobs.length) put(list, empty('jobs', tr('没有任务'), tr('让 AI 助手把构建、测试等耗时命令放到后台执行，进度和结果会出现在这里。')))
    else {
      put(list, ...jobs.map((j) => {
        const [label, kind] = jobState(j)
        return h('button', { type: 'button', class: 'job', 'aria-pressed': String(state.job && jobKey(state.job) === jobKey(j)), onclick: () => select(j), oncontextmenu: (e) => jobMenu(e, j) },
          h('div', { class: 'line' }, h('span', { class: `pill ${kind}` }, label), h('strong', { class: 'cut' }, j.peer), h('small', { class: 'end' }, moment(j.started))),
          h('div', { class: 'mono cut' }, j.cmd.replace(/\s+/g, ' ')),
          h('small', null, j.status === 'running' ? tr('已运行 {0}', duration(Date.now() - new Date(j.started))) : j.ms ? tr('用时 {0}', duration(j.ms)) : ''))
      }))
      list.scrollTop = top
    }
    const running = (state.jobs?.jobs ?? []).filter((j) => j.status === 'running').length
    $('sub').textContent = state.jobs ? `${running ? tr('{0} 个正在运行', running) : tr('没有正在运行的任务')}${state.jobs.failed.length ? tr('；{0} 查询失败', state.jobs.failed.join(tr('、'))) : ''}` : ''
  }

  const killJob = async (j) => {
    if (!await confirmBox({ title: tr('终止这个任务？'), text: tr('{0}：{1}\n\n任务和它启动的所有进程都会结束。', j.peer, j.cmd.slice(0, 200)), action: tr('终止'), danger: true })) return
    await call('KillJob', j.peer, j.id)
    toast(tr('任务已终止'))
    await load()
  }
  const jobMenu = (e, j) => showMenu(e, [
    { text: tr('查看输出'), ico: 'jobs', run: () => select(j) },
    { text: tr('复制命令'), ico: 'copy', run: () => copyText(j.cmd) },
    { text: tr('复制任务 ID'), ico: 'copy', run: () => copyText(j.id) },
    null,
    j.status === 'running' && { text: tr('终止'), ico: 'stop', danger: true, run: () => killJob(j) },
  ])

  const select = (j) => {
    stopLog()
    state.job = j
    fill()
    const log = h('pre', { class: 'log' }), box = h('div', { class: 'scroll' }, log)
    const status = h('span', { class: 'muted' }, tr('正在读取…'))
    const kill = j.status === 'running' && button(tr('终止'), { kind: 'danger small', ico: 'stop', onclick: () => killJob(j) })
    put(side, h('div', { class: 'log-head' }, h('div', { class: 'grow' }, h('strong', null, j.peer), h('div', { class: 'muted mono cut', title: j.cmd }, j.cmd.replace(/\s+/g, ' '))), status, kill || null), box)
    // 合并到每帧写一次，最多保留 5000 行
    let buf = [], lines = 0, frame = 0, dropped = false
    const flush = () => {
      frame = 0
      const stick = box.scrollHeight - box.scrollTop - box.clientHeight < 40
      log.append(document.createTextNode(buf.join('\n') + '\n'))
      lines += buf.length
      buf = []
      while (lines > 5000 && log.childNodes.length > 1) { lines -= log.firstChild.data.split('\n').length - 1; log.firstChild.remove(); dropped = true }
      if (stick) box.scrollTop = box.scrollHeight
      if (ch === channel) status.textContent = dropped ? tr('只显示最近的输出') : ''
    }
    const ch = channel = window.mygo.channel((line) => { buf.push(line); frame ||= requestAnimationFrame(flush) })
    call('JobLog', j.peer, j.id, ch).then(() => {
      if (ch !== channel) return
      if (buf.length) flush()
      if (!lines) status.textContent = tr('没有输出')
      else if (!dropped) status.textContent = ''
      if (j.status === 'running') load()
    }).catch((e) => { if (ch === channel) { status.textContent = ''; put(box, h('div', { class: 'layer-body' }, h('div', { class: 'callout bad' }, message(e)))) } })
  }

  const load = async () => {
    const jobs = await call('Jobs')
    if (gone) return
    state.jobs = jobs
    // 正在看的任务结束后刷新它的状态和“终止”按钮
    const cur = state.job && jobs.jobs.find((j) => jobKey(j) === jobKey(state.job))
    if (cur && cur.status !== state.job.status) select(cur); else fill()
  }
  const tick = () => { timer = setTimeout(async () => { await load().catch(() => {}); if (!gone) tick() }, 10000) }
  leave = () => { gone = true; clearTimeout(timer); stopLog() }
  put($('actions'), button('', { ico: 'refresh', title: tr('刷新'), onclick: load }))
  put($('view'), h('div', { class: 'jobs' },
    h('div', { class: 'panel' }, h('div', { class: 'log-head' }, segmented([['all', tr('全部')], ['running', tr('运行中')], ['bad', tr('失败')]], state.jobFilter, (v) => { state.jobFilter = v; fill() }, tr('按状态筛选'))), list), side))
  fill()
  if (state.job) select(state.job)
  else put(side, empty('jobs', tr('选择一个任务'), tr('实时查看它的输出。')))
  load().catch(fail)
  tick()
}

// ---------- 活动 ----------

const OPS = {
  pair: tr('机器配对'),
  exec: tr('执行命令'), job_start: tr('启动任务'), job_end: tr('任务结束'), job_kill: tr('终止任务'), write: tr('写入文件'), edit: tr('修改文件'), put: tr('上传'), get: tr('下载'), sync: tr('同步'),
  rm: tr('删除'), rollback: tr('撤销'), purge: tr('清理备份'), ls: tr('列目录'), find: tr('查找'), grep: tr('搜索'), read: tr('读取'), upgrade: tr('升级'), restart: tr('重启服务'), stop: tr('停止服务'),
  set_port: tr('更换端口'), workspace: tr('改工作区'), denied: tr('拒绝访问'), auth_fail: tr('令牌无效'), forward: tr('端口转发'), net_connect: tr('网络代理'), desktop_windows: tr('查看窗口'), desktop_screenshot: tr('截屏'), code_expired_stop: tr('授权到期'),
}
const FILE_OPS = new Set(['write', 'edit', 'put', 'get', 'sync', 'rm', 'rollback', 'purge', 'ls', 'find', 'grep', 'read'])
const CMD_OPS = new Set(['exec', 'job_start', 'job_end', 'job_kill'])

async function drawActivity() {
  const list = h('div')
  const fill = () => {
    const items = (state.activity ?? []).filter((a) => state.actFilter === 'all' || (state.actFilter === 'bad' ? !a.ok : (state.actFilter === 'file' ? FILE_OPS : CMD_OPS).has(a.op)))
    if (!items.length) return put(list, empty('activity', tr('没有记录'), tr('其他机器访问本机后，每次操作都会记录在这里，文件改动可以撤销。')))
    let last = ''
    put(list, ...items.flatMap((a) => {
      const d = day(a.ts), head = d !== last && h('div', { class: 'day' }, d)
      last = d
      const who = a.caller === 'default' ? tr('默认令牌') : unnamed(a.caller) ? '' : a.caller
      const undo = async () => {
          if (!await confirmBox({ title: tr('撤销这次改动？'), text: tr('{0}：{1}\n\n文件会恢复到这次操作之前的内容，之后的修改也会丢失。', OPS[a.op], a.text), action: tr('撤销'), danger: true })) return
          await call('Undo', a.opId); toast(tr('已撤销')); await load()
        }
      const menu = (e) => String(getSelection()) || showMenu(e, [a.text && { text: tr('复制内容'), ico: 'copy', run: () => copyText(a.text) }, null, a.undo && { text: tr('撤销'), ico: 'undo', run: undo }])
      return [head, h('div', { class: 'act', oncontextmenu: menu }, h('time', null, clock(a.ts)), h('span', null, OPS[a.op] ?? a.op),
        h('div', { class: 'what' }, a.text && h('div', { class: 'mono', title: a.text }, a.text), h('small', { class: a.ok ? '' : 'err' }, [who, a.ip, a.note || (!a.ok && tr('失败'))].filter(Boolean).join('  '))),
        a.undone ? h('span', { class: 'pill' }, tr('已撤销')) : a.undo ? button(tr('撤销'), { kind: 'small quiet', ico: 'undo', onclick: undo }) : h('span'))].filter(Boolean)
    }))
  }
  const load = async () => { state.activity = await call('Activity'); fill() }
  put($('actions'), button('', { ico: 'refresh', title: tr('刷新'), onclick: load }))
  put($('view'), h('div', { class: 'toolbar' }, segmented([['all', tr('全部')], ['cmd', tr('命令')], ['file', tr('文件')], ['bad', tr('失败')]], state.actFilter, (v) => { state.actFilter = v; fill() }, tr('按类型筛选'))), list)
  if (state.activity) fill(); else put(list, ...skeleton(6, 'line'))
  await load().catch(fail)
}

// ---------- 访问权限 ----------

const section = (title, sub, ...actions) => h('div', { class: 'section' }, h('div', null, h('h3', null, title), sub && h('p', null, sub)), h('div', { class: 'row' }, actions))
const item = (ico, title, sub, ...end) => h('div', { class: 'item' }, typeof ico === 'string' ? icon(ico) : ico, h('div', { class: 'body' }, h('div', null, title), sub && h('small', null, sub)), end)

// 倒计时使用本机时间。
function remaining(t) {
  const mins = Math.ceil((Date.parse(t.expires) - Date.now()) / 60000)
  if (t.expired || mins <= 0) return tr('已过期')
  return mins >= 60 ? tr('剩余 {0} 小时 {1} 分钟', Math.floor(mins / 60), mins % 60) : tr('剩余 {0} 分钟', mins)
}

let accessRevision = 0
async function drawAccess() {
  const revision = ++accessRevision
  if (!state.overview?.initialized) return put($('view'), needSetup())
  if (!$('view').children.length) put($('view'), ...skeleton(5, 'line'))
  put($('actions'), button(tr('邀请访问本机'), { kind: 'primary', ico: 'share', onclick: inviteDialog }))
  let tokens
  try { tokens = await call('Tokens') } catch (e) { return fail(e) }
  if (state.page !== 'access' || revision !== accessRevision) return
  leave?.()
  const timers = []
  const expiry = (t) => {
    const pill = h('span', { class: 'pill warn' }, remaining(t))
    timers.push(() => { pill.textContent = remaining(t) })
    return pill
  }
  const timer = setInterval(() => {
    timers.forEach((tick) => tick())
    if (!document.hidden && !layerOpen() && tokens.some((t) => unnamed(t.name) && !t.ip && !t.expired)) drawAccess()
  }, 15000)
  leave = () => clearInterval(timer)
  const folders = Object.entries(state.overview.self?.workspaces ?? {})
  put($('view'), 
    section(tr('访问者'), tr('每人一个令牌，撤销后几秒内失效')),
    h('div', { class: 'panel' }, tokens.map((t) => t.name === 'default'
      ? item('access', tr('默认令牌'), tr('初始化时生成，保存在 config.toml'))
      : item('access', inviteName(t), [unnamed(t.name) && t.ip && t.hostname, tr('{0} 签发', when(t.created)), t.no_relay && tr('不可借道'), t.expires && tr('{0} 到期', when(t.expires))].filter(Boolean).join(tr('，')),
        t.expires && expiry(t),
        button(tr('重新邀请'), { kind: 'small quiet', onclick: () => inviteDialog(t.name, t) }),
        button(tr('撤销访问'), { kind: 'small', onclick: async () => {
          if (!await confirmBox({ title: tr('撤销 {0} 的访问？', inviteName(t)), text: tr('对方将立即无法访问本机，需要重新邀请才能恢复。'), action: tr('撤销访问'), danger: true })) return
          await call('RevokeToken', t.name); loadRelations(); toast(tr('已撤销 {0}', inviteName(t))); drawAccess()
        } })))),
    section(tr('开放的目录'), tr('文件类操作只能访问这些目录；执行命令不受此限制'), button(tr('添加目录'), { kind: 'small', ico: 'plus', onclick: async () => {
      const f = await call('PickFolder')
      if (!f) return
      while (folders.some(([n]) => n === f.name)) f.name += '-2'
      if (!await confirmBox({ title: tr('开放 {0}？', f.name), text: tr('{0}\n\n访问者可以读取、新建、修改和删除其中的文件。本机服务会重启几秒。', f.path), action: tr('开放') })) return
      await call('AddFolder', f); await loadOverview(); toast(tr('已开放 {0}', f.name)); drawAccess()
    } })),
    h('div', { class: 'panel' }, folders.length ? folders.map(([n, p]) => item('folder', n, p, button('', { kind: 'quiet', ico: 'trash', title: tr('停止开放 {0}', n), onclick: async () => {
      if (!await confirmBox({ title: tr('停止开放 {0}？', n), text: tr('{0}\n\n只是不再允许访问，目录里的文件不受影响。本机服务会重启几秒。{1}', p, folders.length === 1 ? tr('\n\n这是最后一个目录，移除后会改为开放你的整个用户目录。') : ''), action: tr('停止开放'), danger: true })) return
      await call('RemoveFolder', n); await loadOverview(); toast(tr('已停止开放 {0}', n)); drawAccess()
    } }))) : item('folder', 'home', tr('没有指定目录，默认开放你的用户目录'))))
}

const needSetup = () => empty('share', tr('本机还没有开放访问'), tr('现在只能连接其他机器。完成一次设置后，其他机器也能访问本机。'), button(tr('开始设置'), { kind: 'primary', onclick: () => welcome(true) }))

// ---------- Hub ----------

async function drawHub() {
  if (!$('view').children.length) put($('view'), skeleton(4, 'line'))
  const s = await call('Hub').catch(fail)
  if (!s || state.page !== 'hub') return
  const reload = () => { loadHealth(); return drawHub() }
  const invite = button(tr('邀请机器加入'), { kind: 'primary', ico: 'share', onclick: inviteHubDialog })
  put($('actions'), s.joined || s.hosting ? [button('', { ico: 'refresh', title: tr('刷新'), onclick: drawHub }), invite] : null)

  if (!s.joined && !s.hosting) {
    return put($('view'), empty('hub', tr('还没有使用 Hub'), tr('自建 Hub 可以找回机器的新地址。两台机器无法直连时，在被访问的机器上开启中继，就能通过 Hub 建立端到端加密连接。访问仍需配对。'),
      button(tr('加入已有的 Hub'), { kind: 'primary', ico: 'plus', onclick: () => joinHubDialog() }),
      button(tr('在本机运行 Hub'), { onclick: async () => {
        if (!await confirmBox({ title: tr('在本机运行 Hub？'), text: tr('适合一直开机、IP 固定的电脑。Hub 会立即启动，并随开机自动运行。\n\n需要一次管理员确认。'), action: tr('开始运行') })) return
        await call('HostHub'); toast(tr('Hub 已在本机运行')); await reload(); inviteHubDialog()
      } })))
  }
  const where = s.hosting ? tr('本机') : s.addr
  const leaveHub = button(tr('离开'), { kind: 'small', onclick: async () => {
    if (!await confirmBox({ title: tr('离开 Hub？'), text: tr('离开后将停止自动查找地址和建立新的中继连接，仍可直连已登记的机器。'), action: tr('离开'), danger: true })) return
    await call('LeaveHub'); toast(tr('已离开 Hub')); await reload()
  } })
  const stopHub = button(tr('停止运行'), { kind: 'small', onclick: async () => {
    if (!await confirmBox({ title: tr('停止在本机运行 Hub？'), text: tr('已加入的机器将无法自动查找地址，中继连接也会断开{0}。仍可直连。\n\n登记记录会保留，需要一次管理员确认。', s.nodes.length > 1 ? tr('，目前有 {0} 台', s.nodes.length) : ''), action: tr('停止运行'), danger: true })) return
    await call('UnhostHub'); toast(tr('Hub 已停止')); await reload()
  } })
  // 本机每 10 分钟上报一次，超过两轮没有上报说明有问题
  const stale = s.registered && s.seenSecs > 1500
  const bad = s.error || !s.joined, warn = !bad && state.overview.initialized && !s.relayOnline && (!s.registered || stale)
  const now = Date.now() / 1000
  put($('view'),
    h('div', { class: `hero ${bad ? 'bad' : warn ? 'warn' : ''}` }, icon(bad || warn ? 'warn' : 'check'), h('div', { class: 'grow' },
      h('h2', null, s.error ? tr('连不上 Hub') : !s.joined ? tr('本机还没有加入自己运行的 Hub') : warn ? (stale ? tr('本机的地址没有及时上报') : tr('已连接，正在等待本机上报地址')) : s.hosting ? tr('Hub 正在本机运行') : tr('已连接 Hub')),
      h('p', null, s.error ? tr('地址查找和中继暂不可用，仍可直连。') : !s.joined ? tr('点“加入”，让本机也上报地址。') : warn ? tr('刚加入时需要等十几秒。如果一直这样，请到“健康”页确认本机服务正在运行。') : tr('机器换了 IP 后会自动更新，不需要重新配对。'))),
      bad && !s.joined && button(tr('加入'), { kind: 'primary', onclick: async () => { const i = await call('InviteHub'); const j = await call('ParseHub', i.join); await call('JoinHub', { ...j, addr: '127.0.0.1:47822' }); await reload() } })),
    s.error && h('div', { class: 'callout bad' }, s.error),
    section(tr('连接')),
    h('div', { class: 'panel' },
      item('hub', s.hosting ? tr('Hub 由本机运行') : tr('Hub 地址'), s.hosting ? tr('开机自动运行，端口 47822。请保持这台电脑的 IP 不变') : where, s.hosting ? stopHub : s.joined && leaveHub),
      s.joined && !s.error && state.overview.initialized && item('hub', tr('允许通过 Hub 访问本机'),
        !s.relayEnabled ? tr('中继已关闭') : s.relayOnline ? tr('中继在线，已配对的机器可跨网络访问') : tr('中继未连接，请确认本机服务正在运行'),
        button(s.relayEnabled ? tr('关闭中继') : tr('开启中继'), { kind: 'small', onclick: async () => {
          if (!s.relayEnabled && !await confirmBox({ title: tr('开启中继'), text: tr('本机会主动连接 Hub。即使服务只监听回环地址，持有有效配对令牌的机器也能通过 Hub 访问本机。'), action: tr('开启') })) return
          await call('SetHubRelay', !s.relayEnabled)
          await reload()
          setTimeout(() => { if (state.page === 'hub') drawHub() }, 6500)
        } })),
      s.joined && !s.error && item('machines', tr('本机登记的地址'), s.registered ? tr('{0}，{1}上报', s.addrs.join(tr('，')), ago(s.seenSecs)) : state.overview.initialized ? tr('还没有上报') : tr('本机没有开放访问，不需要上报'))),
    s.hosting && [section(tr('已加入的机器'), tr('最近 25 分钟内上报过的显示为绿色')),
      h('div', { class: 'panel' }, s.nodes.length ? s.nodes.map((n) => item(h('span', { class: `dot ${now - n.seen < 1500 ? 'online' : 'offline'}` }), n.name, n.addrs.join(tr('，')), h('span', { class: 'muted' }, ago(Math.max(0, now - n.seen)))))
        : item('machines', tr('还没有机器'), tr('点右上角“邀请机器加入”，在每台机器上执行生成的命令')))])
}

function joinHubDialog(found) {
  openLayer('dialog', tr('加入 Hub'), (layer) => {
    const text = h('textarea', { rows: 4, placeholder: tr('agent-cli-x hub join …'), spellcheck: false, 'data-focus': '' })
    const detail = h('div', { class: 'layer-body' })
    let join = null
    const submit = button(tr('加入'), { kind: 'primary', disabled: true, onclick: async () => {
      await call('JoinHub', join)
      layer.close(); toast(tr('已加入 Hub，本机地址将在十几秒内上报'))
      loadHealth()
      go('hub')
      setTimeout(() => { if (state.page === 'hub') drawHub() }, 12000)
    } })
    const show = (j) => {
      join = j
      submit.disabled = !j
      put(detail, j ? h('dl', { class: 'facts' }, h('dt', null, tr('地址')), h('dd', { class: 'mono' }, j.addr), h('dt', null, tr('指纹')), h('dd', { class: 'mono' }, j.fingerprint))
        : text.value.trim() && h('div', { class: 'callout warn' }, tr('没有认出加入命令。请完整复制以 agent-cli-x hub join 开头的那一行。')))
    }
    text.addEventListener('input', async () => show(await call('ParseHub', text.value)))
    const fill = (j) => { text.value = `agent-cli-x hub join ${j.addr} --key ${j.key} --fingerprint ${j.fingerprint}`; show(j) }
    if (found) fill(found)
    else call('ClipboardHub').then((j) => { if (j && !text.value) fill(j) }).catch(() => {})
    return [layerHead(tr('加入 Hub'), layer, tr('粘贴“邀请机器加入”生成的命令')), h('div', { class: 'layer-body' }, text), detail,
      h('footer', { class: 'layer-foot' }, button(tr('取消'), { onclick: layer.close }), submit)]
  })
}

async function inviteHubDialog() {
  const r = await call('InviteHub')
  const addr = /hub join (\S+)/.exec(r.join)[1]
  let cmd = r.join
  offered = /--key (\S+)/.exec(cmd)[1]
  await call('Copy', cmd)
  openLayer('dialog', tr('邀请机器加入 Hub'), (layer) => {
    const code = h('code', { class: 'code' }, cmd), ips = [addr, ...r.other_ips]
    return [layerHead(tr('邀请机器加入 Hub'), layer), h('div', { class: 'layer-body' },
      h('div', { class: 'row' }, h('span', { class: 'pill ok' }, tr('已复制')), tr('在每台机器上执行这一行，或粘贴到它的 Hub 页。')), code,
      ips.length > 1 && h('div', { class: 'field' }, h('span', null, tr('其他机器连不上时，换一个本机地址')), h('div', null, segmented(ips.map((ip) => [ip, ip]), addr, async (ip) => {
        cmd = r.join.replace(`hub join ${addr} `, `hub join ${ip} `); code.textContent = cmd; await call('Copy', cmd); toast(tr('已复制新的命令'))
      }, tr('本机地址')))),
      h('div', { class: 'callout' }, tr('同一条命令可重复使用。密钥可用于地址查询和申请中继连接，访问机器仍需配对。'))),
      h('footer', { class: 'layer-foot' }, button(tr('再次复制'), { ico: 'copy', onclick: async () => { await call('Copy', cmd); toast(tr('已复制')) } }), button(tr('完成'), { kind: 'primary', onclick: layer.close }))]
  })
}

// ---------- 健康 ----------

const CHECKS = {
  config: tr('配置文件'), workspace: tr('开放目录'), cert: tr('证书指纹'), token: tr('访问令牌'), 'local serve': tr('本机服务'), autostart: tr('开机自启'), firewall: tr('防火墙'), logs: tr('日志目录'),
  hub: 'Hub', 'background jobs': tr('后台任务'),
}
// doctor 的说明是给命令行看的英文，界面上换成中文，原文放在悬停提示里；认不出的照原样显示。
function explain(c) {
  const d = c.detail, addr = /\(([\d.:[\]a-f]+:\d+), pid (\d+), started (\S+)\)/.exec(d)
  const table = {
    config: () => c.status === 'ok' && d.replace(/ \(([^()]*), listening on ([^()]*)\)$/, tr('，监听 $2')),
    workspace: () => c.status === 'ok' ? (d.startsWith('none configured') ? tr('没有指定目录，默认开放你的用户目录') : d.replace(' = ', tr('：'))) : /^(\S+) = (.*) does not exist/.test(d) && tr('{0}：{1} 不存在，请在“访问权限”中移除或重建目录', RegExp.$1, RegExp.$2),
    token: () => /\+ (\d+) caller/.test(d) && tr('默认令牌，另有 {0} 个访问者令牌', RegExp.$1),
    'local serve': () => addr ? tr('正在运行，{0}，{1} 启动', addr[1], when(addr[3])) : d.startsWith('no serve') ? tr('没有运行，其他机器现在无法访问本机') : d.startsWith('running serve is') ? tr('正在运行的是另一个版本，重启后生效') : d.startsWith('something listens') && tr('端口被另一个程序或另一份 agent-cli-x 占用，请先关闭它，或在配置文件中修改 listen'),
    autostart: () => c.status === 'ok' ? tr('重启电脑后自动运行，无需登录') : /not found/.test(d) ? tr('没有设置，重启电脑后其他机器将无法访问') : /is disabled/.test(d) ? tr('自启任务被停用了') : /path differs/.test(d) ? tr('自启任务指向另一份 agent-cli-x，重启后可能运行旧版本') : d.startsWith('scheduled task') && tr('自启任务的设置不完整，长时间运行或使用电池时可能停止'),
    firewall: () => c.status === 'ok' ? (/is off/.test(d) ? tr('Windows 防火墙已关闭，当前不影响连接') : tr('已允许其他机器连接')) : c.status === 'warn' && tr('没有放行，其他机器可能连不上本机'),
    hub: () => c.status === 'ok' ? (d.includes('inbound relay online') ? tr('中继在线，已配对的机器可跨网络访问') : tr('已连接，本机地址变化后其他机器仍能找到')) : tr('请检查 Hub 连接、地址上报和中继状态'),
  }
  return table[c.check]?.() || d
}
const FIX = { 'local serve': tr('启动'), autostart: tr('开启'), firewall: tr('放行') }

function drawHealth() {
  if (state.page !== 'health') return
  if (!state.overview?.initialized) return put($('view'), needSetup())
  const recheck = async () => { await loadHealth() }
  put($('actions'), button(tr('重新检查'), { ico: 'refresh', onclick: recheck }))
  if (!state.health) { put($('view'), ...skeleton(7, 'line')); return }
  const bad = problems(), fixable = bad.filter((c) => FIX[c.check] && (c.check !== 'local serve' || c.detail.startsWith('no serve'))).map((c) => c.check)
  const fix = async (names) => {
    try { await call('Fix', names) } finally { await loadHealth() }
    if (names.every((name) => state.health?.checks?.some((c) => c.check === name && c.status === 'ok'))) toast(tr('已修复'))
    else toast(tr('请查看重新检查后的结果'), { kind: 'info' })
  }
  const worst = bad.some((c) => c.status === 'fail') ? 'bad' : bad.length ? 'warn' : ''
  put($('view'), 
    h('div', { class: `hero ${worst}` }, icon(worst ? 'warn' : 'check'),
      h('div', { class: 'grow' }, h('h2', null, !bad.length ? tr('一切正常') : tr('有 {0} 项需要处理', bad.length)),
        h('p', null, !bad.length ? tr('其他机器可以随时访问本机，重启后也会自动恢复。') : fixable.length ? tr('可以自动修复，修改系统设置时会请求一次管理员权限。') : tr('请按下面的说明处理。'))),
      fixable.length > 0 && button(tr('一键修复'), { kind: 'primary', onclick: () => fix(fixable) })),
    h('div', { class: 'panel' }, state.health.checks.map((c) => item(h('span', { class: `dot ${c.status}` }), CHECKS[c.check] ?? c.check, h('span', { title: c.detail }, explain(c)),
      fixable.includes(c.check) && button(c.check === 'autostart' && c.detail.startsWith('scheduled task') ? tr('修复') : FIX[c.check], { kind: 'small', onclick: () => fix([c.check]) }),
      c.check === 'hub' && button(tr('查看'), { kind: 'small quiet', onclick: () => go('hub') }),
      c.check === 'config' && button(tr('打开位置'), { kind: 'small quiet', onclick: () => call('OpenPlace', 'config') }),
      c.check === 'logs' && button(tr('打开'), { kind: 'small quiet', onclick: () => call('OpenPlace', 'logs') }),
      c.check === 'cert' && button('', { kind: 'quiet', ico: 'copy', title: tr('复制指纹'), onclick: async () => { await call('Copy', c.detail); toast(tr('已复制指纹')) } })))))
}

// ---------- 设置 ----------

async function drawSettings() {
  const o = state.overview
  if (!o) return
  const boot = h('div', null)
  async function loadBoot() {
    if (!o.cliPath) return
    const status = await call('BootStatus').catch(() => 'unknown')
    if (status === 'unsupported') return
    const title = tr('开机运行本机服务')
    if (status === 'unknown') {
      put(boot, item('activity', title, tr('无法读取计划任务'), button(tr('重试'), { onclick: loadBoot })))
      return
    }
    const repair = status === 'misconfigured'
    const enabled = repair || status === 'enabled'
    const set = async (v) => {
      for (const el of boot.querySelectorAll('button, input')) el.disabled = true
      try { await call('SetBoot', v) } finally { await loadBoot() }
    }
    put(boot, item('activity', title,
      repair ? tr('自启任务需要修复') : tr('重启后无需登录即可连接。仅修改计划任务，不调整防火墙。'),
      h('div', { class: 'row' }, repair && button(tr('修复'), { onclick: () => set(true) }),
        toggle(enabled, set, title))))
  }
  loadBoot().catch(fail)
  const save = (patch) => { Object.assign(o.settings, patch); return call('SaveSettings', o.settings) }
  const skills = h('div', { class: 'panel' }, skeleton(1, 'line'))
  put($('view'), 
    section(tr('常规')),
    h('div', { class: 'panel' },
      item('edit', tr('语言'), null, segmented([['system', tr('跟随系统')], ['zh', '中文'], ['en', 'English']], o.settings.language, async (v) => {
        const before = lang
        try { await save({ language: v }) } catch (e) { return fail(e) }
        if (await call('Language') !== before) location.reload()
      }, tr('语言'))),
      item('settings', tr('外观'), null, segmented([['system', tr('跟随系统')], ['light', tr('浅色')], ['dark', tr('深色')]], o.settings.theme, (v) => save({ theme: v }).catch(fail), tr('外观'))),
      item('activity', tr('系统通知'), tr('机器掉线、恢复，以及后台任务结束时提醒'), toggle(o.settings.notify, (v) => save({ notify: v }), tr('系统通知'))),
      boot,
      item('machines', tr('登录后自动打开'), tr('在托盘中运行，持续关注机器状态'), toggle(o.openAtLogin, async (v) => { await call('SetOpenAtLogin', v); o.openAtLogin = v }, tr('登录后自动打开')))),
    section(tr('AI 助手'), tr('安装技能后，可以直接对助手说“在某台机器上跑测试”')), skills,
    section(tr('关于')),
    h('div', { class: 'panel' },
      item('up', tr('桌面版 {0}', o.appVersion), state.update ? tr('可以更新到 {0}', state.update) : tr('免安装版，更新会直接替换当前程序'), button(state.update ? tr('更新') : tr('检查更新'), { kind: 'small', onclick: async () => {
        if (!state.update) state.update = await call('CheckUpdate')
        drawNav()
        if (state.update) updateDialog(); else toast(tr('已是最新版本'))
      } })),
      item('jobs', tr('命令行 {0}', o.cliVersion || tr('未安装')), o.cliPath),
      item('copy', tr('使用文档'), tr('命令、权限和多台机器的说明'), button(tr('打开'), { kind: 'small quiet', onclick: () => call('OpenPlace', 'docs') }))))
  const load = async () => {
    const list = await call('Skills')
    put(skills, ...list.map((s) => item('jobs', s.name, s.state === 'different' ? tr('已安装，但内容与当前版本不同') : s.state === 'current' ? tr('已安装') : s.present ? tr('未安装') : tr('未安装，本机似乎没有使用这个助手'),
      s.state === 'current' ? h('span', { class: 'pill ok' }, tr('最新')) : button(s.state === 'different' ? tr('更新') : tr('安装'), { kind: 'small', onclick: async () => {
        if (s.state === 'different' && !await confirmBox({ title: tr('更新 {0} 的技能？', s.name), text: tr('{0}\n\n如果你手动改过这个文件，改动会被覆盖。', s.path), action: tr('更新') })) return
        await call('InstallSkill', s.id); toast(tr('已为 {0} 安装技能', s.name)); await load()
      } }))))
  }
  load().catch((e) => put(skills, item('warn', tr('无法读取技能状态'), message(e))))
}

function updateDialog() {
  const version = state.update
  openLayer('dialog', tr('更新'), (layer) => {
    const bar = h('i'), body = h('div', { class: 'layer-body' }, h('p', { class: 'muted' }, tr('从 {0} 更新到 {1}。下载并校验后替换当前程序，然后自动重新打开。', state.overview.appVersion, version)))
    const off = window.mygo.on('update:progress', (p) => { bar.style.transform = `scaleX(${p.total > 0 ? p.done / p.total : .1})` })
    layer.onclose = off
    return [layerHead(tr('更新到 {0}', version), layer), body, h('footer', { class: 'layer-foot' },
      button(tr('更新内容'), { kind: 'quiet', onclick: () => call('OpenPlace', 'releases') }),
      button(tr('更新并重新打开'), { kind: 'primary', onclick: async () => {
        bar.style.transform = 'scaleX(0)'
        body.append(h('div', { class: 'progress' }, bar))
        await call('ApplyUpdate', version)
      } }))]
  })
}

// ---------- 首次设置 ----------

const SKIP = 'acx.callerOnly'
function welcome(force, afterSetup) {
  if (!force && localStorage.getItem(SKIP)) return
  document.querySelector('.welcome')?.remove()
  const o = state.overview
  const name = h('input', { type: 'text', value: (o.hostname || 'my-pc').replace(/[^A-Za-z0-9_-]+/g, '-') })
  const folders = [], list = h('div', { class: 'panel' })
  const drawFolders = () => put(list, 
    ...folders.map((f, i) => item('folder', f.name, f.path, button('', { kind: 'quiet', ico: 'close', title: tr('移除 {0}', f.name), onclick: () => { folders.splice(i, 1); drawFolders() } }))),
    h('div', { class: 'item' }, h('div', { class: 'body' }, h('small', null, folders.length ? tr('其他机器只能读写这些目录里的文件') : tr('不选则开放你的整个用户目录'))),
      button(tr('选择目录'), { kind: 'small', ico: 'plus', onclick: async () => {
        const f = await call('PickFolder')
        if (!f || folders.some((x) => x.path === f.path)) return
        while (folders.some((x) => x.name === f.name)) f.name += '-2'
        folders.push(f); drawFolders()
      } })))
  drawFolders()
  const auto = h('input', { type: 'checkbox', checked: true })
  const skills = h('div', { class: 'layer-body', hidden: true })
  const picked = new Set()
  call('Skills').then((all) => {
    const some = all.filter((s) => s.present && s.state === 'missing')
    if (!some.length) return
    skills.hidden = false
    skills.className = 'field'
    put(skills, h('span', null, tr('教会 AI 助手使用')), ...some.map((s) => {
      picked.add(s.id)
      return h('label', { class: 'check' }, h('input', { type: 'checkbox', checked: true, onchange: (e) => e.target.checked ? picked.add(s.id) : picked.delete(s.id) }), s.name)
    }))
  }).catch(() => {})
  const el = h('div', { class: 'welcome' }, h('div', { class: 'strip drag' }), h('div', { class: 'inner' },
    h('div', null, h('img', { src: 'logo.png', width: 52, height: 52, alt: '' }), h('h1', null, tr('让 AI 助手用上你所有的机器')), h('p', { class: 'lead' }, tr('只需设置一次。之后其他机器可以通过邀请访问这台电脑。'))),
    field(tr('这台电脑叫什么'), name, tr('其他机器会看到这个名称')),
    h('div', { class: 'field' }, h('span', null, tr('开放哪些目录')), list),
    h('label', { class: 'check' }, auto, h('span', null, tr('开机自动启动，并允许通过防火墙'), h('small', null, tr('会弹出一次管理员确认。不开启的话，重启后其他机器将无法访问')))),
    skills,
    h('div', { class: 'row' },
      button(tr('开始使用'), { kind: 'primary', onclick: async () => {
        const warnings = await call('Start', { name: name.value.trim(), folders, autostart: auto.checked, skills: [...picked] })
        await loadOverview()
        el.remove()
        warnings.forEach((w) => toast(w, { kind: 'bad' }))
        if (!warnings.length) toast(tr('设置完成，本机可以被访问了'))
        route()
        loadHealth()
        afterSetup?.()
      } }),
      button(tr('跳过，我只连接其他机器'), { kind: 'quiet', onclick: () => { localStorage.setItem(SKIP, '1'); el.remove(); route() } }))))
  document.querySelector('.app').append(el)
  name.focus()
}

// ---------- 快速跳转 ----------

function palette() {
  openLayer('palette', tr('快速跳转'), (layer) => {
    const items = [
      ...(state.machines ?? []).map((m) => ({ text: m.name, note: m.remark || m.addr, ico: 'machines', run: () => machineDrawer(m.name) })),
      ...Object.entries(PAGES).map(([id, p]) => ({ text: p.title, note: tr('页面'), ico: id, run: () => go(id) })),
      { text: tr('添加机器'), note: tr('操作'), ico: 'plus', run: () => addDialog() }, { text: tr('邀请访问本机'), note: tr('操作'), ico: 'share', run: inviteDialog },
    ]
    const input = h('input', { type: 'text', placeholder: tr('搜索机器、页面或操作'), role: 'combobox', 'aria-expanded': 'true', 'aria-controls': 'palette-list', 'data-focus': '' })
    const list = h('ul', { role: 'listbox', id: 'palette-list' })
    let hits = [], at = 0
    const run = (i) => { const x = hits[i]; if (x) { layer.close(); x.run() } }
    const draw = () => {
      const q = input.value.toLowerCase().trim()
      hits = items.filter((x) => `${x.text} ${x.note}`.toLowerCase().includes(q)).slice(0, 30)
      at = Math.max(0, Math.min(at, hits.length - 1))
      put(list, ...hits.map((x, i) => h('li', { role: 'option', id: `opt-${i}`, 'aria-selected': String(i === at), onclick: () => run(i) }, icon(x.ico), x.text, h('small', null, x.note))))
      input.setAttribute('aria-activedescendant', `opt-${at}`)
      list.children[at]?.scrollIntoView({ block: 'nearest' })
    }
    input.addEventListener('input', () => { at = 0; draw() })
    input.addEventListener('keydown', (e) => {
      if (e.key === 'ArrowDown') { at++; e.preventDefault(); draw() }
      if (e.key === 'ArrowUp') { at--; e.preventDefault(); draw() }
      if (e.key === 'Enter' && !e.isComposing) { e.preventDefault(); run(at) }
    })
    draw()
    return [input, list]
  })
}

document.addEventListener('keydown', (e) => {
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') { e.preventDefault(); if (!layerOpen()) palette() }
  if (e.key === '/' && !layerOpen() && !/INPUT|TEXTAREA/.test(document.activeElement.tagName) && $('search')) { e.preventDefault(); $('search').focus() }
})

// 浏览器自带的右键菜单（后退、另存为、打印）在这里没有意义。输入框和选中的文字交给系统菜单，
// 由 Go 侧只留下剪切、复制、粘贴等编辑项；其余位置给出当前页面的操作。
document.addEventListener('contextmenu', (e) => {
  if (e.target.closest('input:not([type=checkbox]), textarea') || String(getSelection())) return
  if (layerOpen() || document.querySelector('.welcome')) return e.preventDefault()
  showMenu(e, [
    { text: tr('刷新'), ico: 'refresh', run: async () => { if (state.page === 'machines') await call('Refresh'); else if (state.page === 'health') await loadHealth(); else route() } },
    null,
    { text: tr('添加机器'), ico: 'plus', run: () => addDialog() },
    { text: tr('邀请访问本机'), ico: 'share', run: () => inviteDialog() },
  ])
})

// ---------- 启动 ----------

window.mygo.on('machine:changed', merge)
window.mygo.on('navigate', go)
window.addEventListener('hashchange', route)
window.addEventListener('focus', () => {
  offerClipboard()
  if (state.page === 'machines') loadRelations()
})

async function start() {
  await loadOverview()
  route()
  if (!state.overview.initialized && state.overview.cliPath) welcome()
  loadHealth()
  state.machines = await call('Machines')
  loadRelations()
  if (state.page === 'machines') drawMachines(); else drawNav()
  offerClipboard()
  // 每天自动检查一次更新，失败不打扰
  const check = () => call('CheckUpdate').then((v) => { state.update = v; drawNav() }).catch(() => {})
  check()
  setInterval(check, 24 * 3600e3)
  setInterval(loadHealth, 5 * 60e3)
}
start().catch((e) => { route(); fail(e) })
