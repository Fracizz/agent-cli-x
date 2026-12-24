// 界面语言。源文本是中文，英文见 en.js；缺译时显示中文，由 Go 测试保证词典完整。
// 语言在加载前就已确定（顶层 await），切换语言时重新加载页面，因此模块里的常量可以直接翻译。
import en from './en.js'

export const lang = await window.mygo.call('Desk.Language')
document.documentElement.lang = lang === 'en' ? 'en' : 'zh-CN'

// tr('{0} 个任务', 3)：{n} 是第 n 个参数。英文用“单数 | 复数”，按第一个数字参数选择。
export function tr(text, ...args) {
  let s = lang === 'en' ? en[text] ?? text : text
  if (s.includes(' | ')) s = s.split(' | ')[args.find((a) => typeof a === 'number') === 1 ? 0 : 1]
  return s.replace(/\{(\d)\}/g, (_, i) => args[i] ?? '')
}
