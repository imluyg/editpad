// 离线把官方规范样例的参考 AST 投影为 Editpad 预览模型可比较的语义。
// 只在更新语料时运行；Rust 测试不依赖 Node，也不访问网络。
import fs from 'node:fs'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {fromMarkdown} from 'mdast-util-from-markdown'
import {gfm} from 'micromark-extension-gfm'
import {gfmFromMarkdown} from 'mdast-util-gfm'
import {definitions} from 'mdast-util-definitions'

const here = path.dirname(fileURLToPath(import.meta.url))
const root = path.resolve(here, '../..')
// 安装依赖后可把本文件复制到临时的 node_modules 旁运行；这两个覆盖项只供这种离线运行使用。
const specDir = process.env.EDITPAD_MARKDOWN_SPEC_DIR || path.join(here, 'spec')
const outRoot = process.env.EDITPAD_MARKDOWN_OUT_DIR || path.join(root, 'crates/core/tests/fixtures/markdown')

const STYLE_ORDER = ['bold', 'italic', 'code', 'strike', 'link', 'image']
class Unsupported extends Error {}

const cmSlugs = {
  'Tabs': 'tabs',
  'Backslash escapes': 'backslash-escapes',
  'Entity and numeric character references': 'entities',
  'Precedence': 'precedence',
  'Thematic breaks': 'thematic-breaks',
  'ATX headings': 'atx-headings',
  'Setext headings': 'setext-headings',
  'Indented code blocks': 'indented-code',
  'Fenced code blocks': 'fenced-code',
  'HTML blocks': 'html-blocks',
  'Link reference definitions': 'link-definitions',
  'Paragraphs': 'paragraphs',
  'Blank lines': 'blank-lines',
  'Block quotes': 'block-quotes',
  'List items': 'list-items',
  'Lists': 'lists',
  'Inlines': 'inlines',
  'Code spans': 'code-spans',
  'Emphasis and strong emphasis': 'emphasis',
  'Links': 'links',
  'Images': 'images',
  'Autolinks': 'autolinks',
  'Raw HTML': 'raw-html',
  'Hard line breaks': 'hard-breaks',
  'Soft line breaks': 'soft-breaks',
  'Textual content': 'textual-content',
}
const gfmSlugs = {
  'Tables (extension)': 'tables',
  'Task list items (extension)': 'task-list',
  'Strikethrough (extension)': 'strikethrough',
  'Autolinks (extension)': 'autolink-literals',
  'Disallowed Raw HTML (extension)': 'disallowed-raw-html',
}

// 产品有意不跟随规范基线的样例：原因写进对应语料的 deviation，测试不再把它当差异。
// 这里不登记解析缺陷；状态未知或有公开承诺的语法必须留在可比较集合里。
const INTENTIONAL = new Map([
  ['commonmark/autolinks', new Map([
    [596, '只把 http(s) 视为可点击的 URL；其他 URI scheme 保持字面量'],
    [597, '只把 http(s) 视为可点击的 URL；非 http(s) 的 scheme 保持字面量'],
    [598, '只把 http(s) 视为可点击的 URL；非 http(s) 的 scheme 保持字面量'],
    [599, '只把 http(s) 视为可点击的 URL；未知 scheme 保持字面量'],
    [601, '只把 http(s) 视为可点击的 URL；不以双斜杠开头的 scheme 保持字面量'],
    [604, '预览不自动识别邮件地址'],
    [605, '预览不自动识别邮件地址'],
  ])],
  ['gfm/autolink-literals', new Map([
    [622, 'www 字面量补 https 目标，避免在预览里点开明文 http'],
    [623, 'www 字面量补 https 目标，避免在预览里点开明文 http'],
    [624, 'www 字面量补 https 目标，避免在预览里点开明文 http'],
    [625, 'www 字面量补 https 目标，避免在预览里点开明文 http'],
    [626, 'www 字面量补 https 目标，避免在预览里点开明文 http'],
    [627, 'www 字面量补 https 目标，避免在预览里点开明文 http'],
    [628, 'www 字面量补 https 目标，避免在预览里点开明文 http'],
    [630, '预览不自动识别邮件地址'],
    [631, '预览不自动识别邮件地址'],
    [632, '预览不自动识别邮件地址'],
    [633, '预览不自动识别邮件地址'],
    [634, '预览不自动识别邮件地址'],
    [635, '预览不自动识别邮件地址'],
  ])],
  ['commonmark/block-quotes', new Map([
    [251, '连续但深度不同的引用按各自深度拆成相邻引用块，不合并成一个容器'],
  ])],
  ['commonmark/indented-code', new Map([
    [109, '列表缩进按源码列宽分档，不按参考 AST 的容器层级重算；只比较视觉列宽口径'],
  ])],
  ['commonmark/list-items', new Map([
    [291, '列表缩进按源码列宽分档，不按参考 AST 的容器层级重算；只比较视觉列宽口径'],
    [295, '列表缩进按源码列宽分档，不按参考 AST 的容器层级重算；只比较视觉列宽口径'],
    [296, '列表缩进按源码列宽分档，不按参考 AST 的容器层级重算；只比较视觉列宽口径'],
    [297, '列表缩进按源码列宽分档，不按参考 AST 的容器层级重算；只比较视觉列宽口径'],
    [260, '引用内的列表随引用深度拆块；混深引用不合并成一个容器'],
    [298, '相同行上的连续列表标记不展开为嵌套列表；嵌套只由行首缩进决定'],
    [299, '相同行上的连续列表标记不展开为嵌套列表；嵌套只由行首缩进决定'],
  ])],
  ['commonmark/lists', new Map([
    [310, '列表缩进按源码列宽分档，不按参考 AST 的容器层级重算；只比较视觉列宽口径'],
    [311, '列表缩进按源码列宽分档，不按参考 AST 的容器层级重算；只比较视觉列宽口径'],
    [312, '列表缩进按源码列宽分档，不按参考 AST 的容器层级重算；只比较视觉列宽口径'],
    [313, '列表缩进按源码列宽分档，4 空格的续行仍归入更深一档列表而不按缩进代码处理'],
  ])],
])

function styles(list) {
  return STYLE_ORDER.filter((name) => list.includes(name))
}

function canonical(spans) {
  const out = []
  for (const span of spans) {
    if (!span.text) continue
    const item = {
      text: span.text,
      styles: styles(span.styles ?? []),
      link: span.link ?? null,
    }
    const prev = out.at(-1)
    if (prev && prev.link === item.link &&
        prev.styles.join(',') === item.styles.join(',')) {
      prev.text += item.text
    } else {
      out.push(item)
    }
  }
  return out
}

function frontMatter(markdown) {
  const lines = markdown.split(/\r\n|\n|\r/)
  const opener = lines[0]
  if (opener !== '---' && opener !== '+++') return false
  for (let i = 1; i < lines.length; i++) {
    const t = lines[i].trim()
    if (t === opener || (opener === '---' && t === '...')) return true
  }
  return false
}

function project(markdown, gfmMode) {
  if (frontMatter(markdown)) {
    throw new Unsupported('文件头 front matter 按项目约定整块隐藏')
  }
  const tree = fromMarkdown(markdown, gfmMode
    ? {extensions: [gfm()], mdastExtensions: [gfmFromMarkdown()]}
    : undefined)
  const getDef = definitions(tree)

  function unsupportedNode(node) {
    if (node.type === 'html') throw new Unsupported('原始 HTML 不进入预览')
    throw new Unsupported('参考 AST 节点 ' + node.type + ' 不在预览承诺范围内')
  }

  function inlineOne(node, add, link, ctx) {
    switch (node.type) {
      case 'text':
        add(node.value.replace(/\n/g, ' '), {base: ctx.base}, link)
        return
      case 'emphasis':
        for (const c of node.children) inlineOne(c, add, link, {...ctx, base: [...ctx.base, 'italic']})
        return
      case 'strong':
        for (const c of node.children) inlineOne(c, add, link, {...ctx, base: [...ctx.base, 'bold']})
        return
      case 'delete':
        for (const c of node.children) inlineOne(c, add, link, {...ctx, base: [...ctx.base, 'strike']})
        return
      case 'inlineCode':
        // mdast 保留行尾；CommonMark 渲染时把代码段里的换行折成空格。
        add(node.value.replace(/\r?\n/g, ' '), {base: [...ctx.base, 'code']}, link)
        return
      case 'break':
        add('\n', {base: [...ctx.base]}, link)
        return
      case 'html': {
        const br = /^<br\s*\/?>$/i.test(node.value.trim())
        if (!br) unsupportedNode(node)
        add('\n', {base: [...ctx.base]}, link)
        return
      }
      case 'link':
        for (const c of node.children) inlineOne(c, add, node.url, {...ctx, base: [...ctx.base, 'link']})
        return
      case 'linkReference': {
        const def = getDef(node.identifier)
        if (def) {
          for (const c of node.children) inlineOne(c, add, def.url, {...ctx, base: [...ctx.base, 'link']})
        } else {
          add('[', {base: ctx.base}, null)
          for (const c of node.children) inlineOne(c, add, null, ctx)
          add(']', {base: ctx.base}, null)
          if (node.referenceType === 'collapsed') add('[]', {base: ctx.base}, null)
          else if (node.referenceType === 'full') add('[' + (node.label ?? '') + ']', {base: ctx.base}, null)
        }
        return
      }
      case 'image':
        add(node.alt ?? '', {base: [...ctx.base, 'link', 'image']}, node.url)
        return
      case 'imageReference': {
        const def = getDef(node.identifier)
        if (def) {
          add(node.alt ?? '', {base: [...ctx.base, 'link', 'image']}, def.url)
        } else {
          const suffix = node.referenceType === 'collapsed' ? '[]' : node.referenceType === 'full' ? '[' + (node.label ?? '') + ']' : ''
          add('![' + (node.alt ?? '') + ']' + suffix, {base: ctx.base}, null)
        }
        return
      }
      default:
        unsupportedNode(node)
    }
  }

  function inline(nodes) {
    const spans = []
    const add = (text, opts = {}, link = null) => {
      spans.push({text, styles: [...(opts.base ?? [])], link: link || null})
    }
    for (const node of nodes) inlineOne(node, add, null, {base: []})
    return canonical(spans)
  }

  function codeLines(value) {
    if (value === '') return []
    const s = value.endsWith('\n') ? value.slice(0, -1) : value
    return s.split('\n')
  }

  function flattenList(node, indent, out) {
    node.children.forEach((item, index) => {
      const paragraphs = []
      const nested = []
      for (const child of item.children) {
        if (child.type === 'paragraph') paragraphs.push(child)
        else if (child.type === 'list') nested.push(child)
        else unsupportedNode(child)
      }
      if (paragraphs.length > 1) {
        throw new Unsupported('单个列表项含多个段落，超出预览的单行内列表项模型')
      }
      let spans = []
      if (paragraphs.length === 1) spans = inline(paragraphs[0].children)
      else if (nested.length === 0 && item.children.length !== 0) throw new Unsupported('列表项含不能表示的内容')
      out.push({
        type: 'list_item',
        order: node.ordered ? (node.start ?? 1) + index : null,
        indent,
        task: typeof item.checked === 'boolean' ? item.checked : null,
        spans,
      })
      for (const child of nested) flattenList(child, indent + 1, out)
    })
  }

  function emitQuote(children, depth, out) {
    let buf = []
    const flush = () => {
      if (buf.length) {
        out.push({type: 'quote', depth, blocks: buf})
        buf = []
      }
    }
    for (const child of children) {
      if (child.type === 'blockquote') {
        flush()
        emitQuote(child.children, depth + 1, out)
      } else {
        buf.push(...block(child))
      }
    }
    flush()
  }

  function block(node) {
    switch (node.type) {
      case 'paragraph':
        return [{type: 'paragraph', spans: inline(node.children)}]
      case 'heading':
        return [{type: 'heading', level: node.depth, spans: inline(node.children)}]
      case 'code':
        return [{type: 'code_block', lang: node.lang ?? null, lines: codeLines(node.value)}]
      case 'thematicBreak':
        return [{type: 'rule'}]
      case 'definition':
        return []
      case 'blockquote': {
        if (node.children.length === 0) return [{type: 'quote', depth: 1, blocks: []}]
        const out = []
        emitQuote(node.children, 1, out)
        // 只含定义等不产生渲染块的引用仍会留下一个空引用容器。
        if (out.length === 0) out.push({type: 'quote', depth: 1, blocks: []})
        return out
      }
      case 'list': {
        const out = []
        flattenList(node, 0, out)
        return out
      }
      case 'table': {
        if (node.children.length === 0) throw new Unsupported('空表格')
        const cell = (c) => inline(c.children)
        const header = node.children[0].children.map(cell)
        const columns = header.length
        // mdast 保留原始单元格数；GFM 渲染时缺格补空、多出来的格被截掉。
        const rows = node.children.slice(1).map((r) => {
          const cells = r.children.slice(0, columns).map(cell)
          while (cells.length < columns) cells.push([])
          return cells
        })
        const align = node.align.map((a) => a ?? 'left')
        return [{type: 'table', align, header, rows}]
      }
      case 'html':
        throw new Unsupported('原始 HTML 不进入预览')
      default:
        unsupportedNode(node)
    }
  }

  const blocks = []
  for (const node of tree.children) blocks.push(...block(node))
  return {blocks}
}

function writeJson(file, value) {
  fs.mkdirSync(path.dirname(file), {recursive: true})
  fs.writeFileSync(file, JSON.stringify(value, null, 2) + '\n')
}

const cm = JSON.parse(fs.readFileSync(path.join(specDir, 'commonmark-0.31.2.json'), 'utf8'))
const gfmSpec = JSON.parse(fs.readFileSync(path.join(specDir, 'gfm-0.29.json'), 'utf8'))
const cases = [
  ...cm.map((c) => ({source: 'commonmark', number: c.example, section: c.section, markdown: c.markdown, slug: cmSlugs[c.section]})),
  ...gfmSpec.filter((c) => gfmSlugs[c.section]).map((c) => ({source: 'gfm', number: c.number, section: c.section, markdown: c.markdown, slug: gfmSlugs[c.section]})),
]

let ok = 0, dev = 0
const perSection = new Map()
for (const c of cases) {
  if (!c.slug) throw new Error('unknown section ' + c.section)
  const sectionKey = c.source + '/' + c.slug
  if (!perSection.has(sectionKey)) perSection.set(sectionKey, [])
  let entry
  try {
    if (c.slug === 'html-blocks' || c.slug === 'raw-html' || c.slug === 'disallowed-raw-html') {
      throw new Unsupported('原始 HTML 不在预览渲染范围')
    }
    const intentional = INTENTIONAL.get(c.source + '/' + c.slug)?.get(c.number);
    if (intentional) throw new Unsupported(intentional)
    const expected = project(c.markdown, c.source === 'gfm')
    if (c.source === 'commonmark') {
      // 预览始终启用 GFM 扩展。先看参考实现开启扩展后的投影是否与本例不同；
      // 只有确实被扩展改写的样例才是永久偏差，其余仍按 CommonMark 基线比较。
      let extended = expected
      try { extended = project(c.markdown, true) } catch (err) { if (!(err instanceof Unsupported)) throw err }
      if (JSON.stringify(extended.blocks) !== JSON.stringify(expected.blocks)) {
        throw new Unsupported('预览始终启用 GFM 扩展；本样例的 CommonMark 基线会被扩展语义改写')
      }
    }
    entry = {number: c.number, section: c.section, markdown: c.markdown, expected: expected.blocks}
    ok++
  } catch (err) {
    if (!(err instanceof Unsupported)) throw err
    entry = {number: c.number, section: c.section, markdown: c.markdown, deviation: err.message}
    dev++
  }
  perSection.get(sectionKey).push(entry)
}
for (const [key, entries] of perSection) writeJson(path.join(outRoot, key + '.json'), entries)

const gfmCases = gfmSpec.filter((c) => gfmSlugs[c.section])
const manifest = {
  commonmark: {version: '0.31.2', url: 'https://spec.commonmark.org/0.31.2/', examples: cm.length},
  gfm: {version: '2026-12-30 fetched', url: 'https://github.github.com/gfm/', examples: gfmCases.length},
  generator: 'tools/markdown-conformance/generate.mjs',
  reference: 'mdast-util-from-markdown 2.1.0 / micromark-extension-gfm 3.0.0 / mdast-util-gfm 3.1.0',
  counts: {total: cases.length, expected: ok, deviations: dev},
}
writeJson(path.join(outRoot, 'manifest.json'), manifest)
console.log(JSON.stringify(manifest.counts), [...perSection].map(([k, v]) => k + ':' + v.length).join(' '))

