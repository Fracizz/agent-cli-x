// 界面基础：DOM 构造、图标、弹层、提示。远端数据一律作为文本节点插入，不拼 HTML。
import { lang, tr } from './i18n.js'

export function h(tag, props, ...children) {
  const el = document.createElement(tag)
  for (const [k, v] of Object.entries(props ?? {})) {
    if (v === undefined || v === null || v === false) continue
    if (k.startsWith('on')) el.addEventListener(k.slice(2), v)
    else if (k === 'class') el.className = v
    else if (k in el && k !== 'list' && k !== 'form') el[k] = v
    else el.setAttribute(k, v === true ? '' : v)
  }
  el.append(...children.flat(Infinity).filter((c) => c !== null && c !== undefined && c !== false))
  return el
}

// put 替换全部子节点，忽略 false / null / undefined，便于写条件内容。
export const put = (el, ...children) => el.replaceChildren(...children.flat(Infinity).filter((c) => c !== null && c !== undefined && c !== false))

const PATHS = {
  machines: 'M4 5h16v10H4zM9 19h6M12 15v4',
  jobs: 'M5 6l4 4-4 4M12 15h7',
  activity: 'M3 12h4l3-8 4 16 3-8h4',
  access: 'M8 15a4 4 0 1 1 3.5-6H21v3h-2v3h-3v-3h-4.5A4 4 0 0 1 8 15zM8 11v.01',
  hub: 'M12 8a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM5 22a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM19 22a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM12 8v4M12 12l-5.2 4.6M12 12l5.2 4.6',
  health: 'M12 21s-8-4.6-8-10.5A4.5 4.5 0 0 1 12 7a4.5 4.5 0 0 1 8 3.5C20 16.4 12 21 12 21z',
  settings: 'M4 7h10M18 7h2M4 17h2M10 17h10M14 4.5v5M6 14.5v5',
  both: 'M4 8h15M15 4l4 4-4 4M20 16H5M9 12l-4 4 4 4',
  out: 'M4 12h16M14 6l6 6-6 6',
  in: 'M20 12H4M10 6l-6 6 6 6',
  search: 'M11 18a7 7 0 1 0 0-14 7 7 0 0 0 0 14zM20 20l-4-4',
  plus: 'M12 5v14M5 12h14',
  share: 'M4 12v7h16v-7M12 15V4M8 8l4-4 4 4',
  refresh: 'M20 11a8 8 0 1 0-.7 4.5M20 5v6h-6',
  close: 'M6 6l12 12M18 6L6 18',
  copy: 'M9 9h11v11H9zM5 15H4V4h11v1',
  folder: 'M3 6h6l2 2h10v11H3z',
  check: 'M5 12.5l4.5 4.5L19 7.5',
  warn: 'M12 4l9 16H3zM12 10v4M12 17v.01',
  undo: 'M9 14l-5-5 5-5M4 9h10a6 6 0 0 1 0 12h-3',
  up: 'M12 19V5M6 11l6-6 6 6',
  trash: 'M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13',
  edit: 'M4 20h4L19 9l-4-4L4 16z',
  stop: 'M7 7h10v10H7z',
}

export function icon(name) {
  const ns = 'http://www.w3.org/2000/svg'
  const svg = document.createElementNS(ns, 'svg')
  svg.setAttribute('viewBox', '0 0 24 24')
  svg.setAttribute('aria-hidden', 'true')
  const p = document.createElementNS(ns, 'path')
  p.setAttribute('d', PATHS[name])
  svg.append(p)
  return svg
}

// button 在 onclick 返回的 Promise 完成前显示忙碌并防止重复点击；出错时弹提示。
export function button(label, { kind = '', ico, onclick, title, disabled } = {}) {
  const b = h('button', { type: 'button', class: `btn ${kind}`, title, 'aria-label': label ? undefined : title, disabled },
    ico && icon(ico), label && h('span', null, label))
  b.addEventListener('click', async (e) => {
    if (b.classList.contains('busy')) return
    const r = onclick?.(e)
    if (!(r instanceof Promise)) return
    b.classList.add('busy')
    b.setAttribute('aria-busy', 'true')
    try { await r } catch (err) { fail(err) }
    b.classList.remove('busy')
    b.removeAttribute('aria-busy')
  })
  return b
}

export function toast(text, { kind = 'ok', action, onaction, ms } = {}) {
  const [head, ...rest] = String(text).split('\n')
  const el = h('div', { class: `toast ${kind}` },
    icon({ ok: 'check', work: 'refresh' }[kind] ?? 'warn'),
    h('div', { class: 'toast-text' }, h('strong', null, head), rest.length > 0 && h('small', null, rest.join('\n'))),
    action && h('button', { type: 'button', class: 'btn small', onclick: () => { close(); onaction() } }, action),
    h('button', { type: 'button', class: 'icon-btn', 'aria-label': tr('关闭'), onclick: () => close() }, icon('close')))
  const close = () => { el.classList.add('out'); setTimeout(() => el.remove(), 160) }
  const box = document.getElementById('toasts')
  box.append(el)
  while (box.children.length > 4) box.firstChild.remove()
  if (kind !== 'work') setTimeout(close, ms ?? (kind === 'ok' ? 3500 : 9000)) // work 由调用方在完成后关闭
  return close
}

export const message = (err) => String(err?.message ?? err)
export const fail = (err) => toast(message(err), { kind: 'bad' })

// 弹层：对话框和右侧抽屉共用。Esc、点遮罩关闭，焦点限制在弹层内，关闭后还给原元素。
const stack = []
export function openLayer(kind, label, build) {
  const back = document.activeElement
  const panel = h('div', { class: kind, role: 'dialog', 'aria-modal': 'true', 'aria-label': label })
  const wrap = h('div', { class: `scrim ${kind}-scrim`, onpointerdown: (e) => { if (e.target === wrap) close() } }, panel)
  let closed = false
  const close = () => {
    if (closed) return
    closed = true
    stack.splice(stack.indexOf(layer), 1)
    wrap.classList.add('out')
    setTimeout(() => wrap.remove(), 180)
    layer.onclose?.()
    if (back?.isConnected) back.focus()
  }
  const layer = { panel, close, onclose: null }
  stack.push(layer)
  panel.append(...[build(layer)].flat())
  document.getElementById('layer').append(wrap)
  ;(panel.querySelector('[data-focus]') ?? panel.querySelector('input,textarea,button'))?.focus()
  return layer
}
export const layerOpen = () => stack.length > 0

document.addEventListener('keydown', (e) => {
  const top = stack.at(-1)
  if (!top) return
  if (e.key === 'Escape') { e.preventDefault(); top.close() }
  if (e.key === 'Tab') {
    const all = [...top.panel.querySelectorAll('button,input,textarea,select,a[href]')].filter((x) => !x.disabled && x.offsetParent)
    if (!all.length) return
    const [first, last] = [all[0], all.at(-1)]
    if (e.shiftKey && document.activeElement === first) { e.preventDefault(); last.focus() }
    else if (!e.shiftKey && document.activeElement === last) { e.preventDefault(); first.focus() }
  }
})

// ---------- 右键菜单 ----------

let closeMenu = null
// showMenu 在鼠标处显示菜单；items 为 { text, ico, run, danger }，null 是分隔线。run 出错时弹提示。
export function showMenu(e, items) {
  e.preventDefault()
  e.stopPropagation()
  closeMenu?.()
  items = items.filter((x, i, all) => x !== false && x !== undefined && !(x === null && (i === 0 || i === all.length - 1)))
  const back = document.activeElement
  const el = h('div', { class: 'menu', role: 'menu', tabIndex: -1 }, items.map((x) => x === null ? h('hr') : h('button', {
    type: 'button', role: 'menuitem', class: x.danger ? 'danger' : '', onclick: () => { close(); Promise.resolve().then(x.run).catch(fail) },
  }, icon(x.ico), h('span', null, x.text))))
  const close = () => {
    if (closeMenu !== close) return
    closeMenu = null
    off.abort()
    el.remove()
    if (back?.isConnected) back.focus({ preventScroll: true })
  }
  const off = new AbortController(), on = (target, type, fn) => target.addEventListener(type, fn, { signal: off.signal, capture: true })
  closeMenu = close
  document.body.append(el)
  // 键盘的菜单键没有鼠标位置，用元素左下角
  const r = e.target.getBoundingClientRect(), keyboard = e.clientX === 0 && e.clientY === 0
  const x = keyboard ? r.left + 12 : e.clientX, y = keyboard ? r.top + Math.min(r.height, 36) : e.clientY
  el.style.left = `${Math.max(8, Math.min(x, innerWidth - el.offsetWidth - 8))}px`
  el.style.top = `${Math.max(8, y + el.offsetHeight + 8 > innerHeight ? y - el.offsetHeight : y)}px`
  el.focus({ preventScroll: true })
  on(document, 'pointerdown', (ev) => { if (!el.contains(ev.target)) close() })
  on(document, 'scroll', close)
  // 捕获阶段也会收到菜单把焦点交给按钮时的 blur，不能在 click 前移除菜单。
  on(window, 'blur', (ev) => { if (ev.target === window) close() })
  on(window, 'resize', close)
  on(document, 'keydown', (ev) => {
    const all = [...el.querySelectorAll('button')], at = all.indexOf(document.activeElement)
    const move = { ArrowDown: at + 1, ArrowUp: at < 0 ? all.length - 1 : at - 1, Home: 0, End: all.length - 1 }[ev.key]
    if (move !== undefined) all[(move + all.length) % all.length].focus()
    else if (ev.key === 'Escape' || ev.key === 'Tab') close()
    else return
    ev.preventDefault()
    ev.stopPropagation()
  })
}

export const layerHead = (title, layer, sub) => h('header', { class: 'layer-head' },
  h('div', null, h('h2', null, title), sub && h('p', null, sub)),
  h('button', { type: 'button', class: 'icon-btn', 'aria-label': tr('关闭'), onclick: layer.close }, icon('close')))

export function confirmBox({ title, text, action, danger }) {
  return new Promise((resolve) => {
    let yes = false
    const layer = openLayer('dialog', title, (l) => [
      layerHead(title, l),
      h('p', { class: 'dialog-text' }, text),
      h('footer', { class: 'layer-foot' },
        button(tr('取消'), { onclick: () => l.close() }),
        button(action, { kind: danger ? 'danger' : 'primary', onclick: () => { yes = true; l.close() } })),
    ])
    layer.onclose = () => resolve(yes)
  })
}

export function segmented(options, value, onchange, label) {
  const box = h('div', { class: 'seg', role: 'radiogroup', 'aria-label': label })
  const draw = () => box.replaceChildren(...options.map(([v, text]) => h('button', {
    type: 'button', role: 'radio', 'aria-checked': String(v === value), class: v === value ? 'on' : '',
    onclick: () => { value = v; draw(); box.querySelector('.on').focus(); onchange(v) },
  }, text)))
  draw()
  return box
}

export function toggle(checked, onchange, label) {
  const input = h('input', { type: 'checkbox', role: 'switch', checked, 'aria-label': label })
  input.addEventListener('change', async () => {
    try { await onchange?.(input.checked) } catch (e) { input.checked = !input.checked; fail(e) }
  })
  return h('span', { class: 'switch' }, input, h('i'))
}

export const field = (label, control, hint) => h('label', { class: 'field' }, h('span', null, label), control, hint && h('small', null, hint))
export const empty = (ico, title, text, ...actions) => h('div', { class: 'empty' }, icon(ico), h('h3', null, title), h('p', null, text), h('div', { class: 'row' }, actions))
export const skeleton = (n, cls) => Array.from({ length: n }, () => h('div', { class: `skeleton ${cls}` }))

const two = (n) => String(n).padStart(2, '0')
export function clock(iso) {
  const d = new Date(iso)
  return Number.isNaN(+d) ? '' : `${two(d.getHours())}:${two(d.getMinutes())}`
}
export function day(iso) {
  const d = new Date(iso), now = new Date()
  const diff = Math.round((new Date(now.getFullYear(), now.getMonth(), now.getDate()) - new Date(d.getFullYear(), d.getMonth(), d.getDate())) / 864e5)
  if (diff === 0) return tr('今天')
  if (diff === 1) return tr('昨天')
  return new Intl.DateTimeFormat(lang === 'en' ? 'en' : 'zh-CN', { month: 'short', day: 'numeric', year: d.getFullYear() === now.getFullYear() ? undefined : 'numeric' }).format(d)
}
export function ago(secs) {
  if (secs < 60) return tr('刚刚')
  if (secs < 3600) return tr('{0} 分钟前', Math.floor(secs / 60))
  if (secs < 86400) return tr('{0} 小时前', Math.floor(secs / 3600))
  return tr('{0} 天前', Math.floor(secs / 86400))
}
// 句子中间的时间：英文的 Today 小写
export const when = (iso) => { const s = moment(iso); return lang === 'en' ? s.replace(/^(Today|Yesterday)/, (w) => w.toLowerCase()) : s }
export const moment = (iso) => iso ? `${day(iso)} ${clock(iso)}` : ''
export function duration(ms) {
  const s = Math.max(0, Math.round(ms / 1000))
  if (s < 60) return tr('{0} 秒', s)
  if (s < 3600) return tr('{0} 分 {1} 秒', Math.floor(s / 60), s % 60)
  return tr('{0} 小时 {1} 分', Math.floor(s / 3600), Math.floor(s % 3600 / 60))
}
