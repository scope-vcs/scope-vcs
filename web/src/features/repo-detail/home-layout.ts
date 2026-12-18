import { layoutColor, protectControlColors } from './home-layout-colors'
import { sharedLayoutComponents } from './shared-layout-components'

const tags = new Set('section article div header footer nav h1 h2 h3 p small strong em span ul ol li a'.split(' '))
const inline = new Set(['strong', 'em', 'small', 'span', 'a'])
const textTags = new Set(['p', 'h1', 'h2', 'h3', ...inline])
const components = new Set([
  'scope-description', 'scope-files', 'scope-shortcuts', 'scope-readme', 'scope-requests', 'scope-updates', 'scope-runs',
  ...sharedLayoutComponents.map(name => `scope-${name}`),
])
const choices = new Map([
  ['display', ['flex', 'grid', 'block']],
  ['flex-direction', ['column', 'row']],
  ['align-items', ['start', 'center', 'end', 'stretch']],
  ['justify-content', ['start', 'center', 'end', 'space-between']],
  ['text-align', ['left', 'right', 'center']],
  ['font-weight', ['400', '500', '600', '700']],
])

function parseStyle(input: string) {
  const style: Record<string, string> = {}
  for (const pair of input.split(';')) {
    if (!pair.trim()) continue
    const [key, value, extra] = pair.split(':').map(s => s.trim())
    if (!key || !value || extra !== undefined) throw new Error('Invalid style declaration.')
    if (key === 'color' || key === 'background-color') {
      style[key === 'color' ? 'color' : 'backgroundColor'] = /^#[a-fA-F0-9]{6}$/.test(value) ? value : layoutColor(value, key === 'background-color')
      continue
    }
    const allowed = choices.get(key)?.includes(value) === true
      || (['padding', 'margin-top', 'margin-bottom', 'gap', 'border-radius', 'font-size'].includes(key)
        && /^\d{1,2}px$/.test(value) && parseInt(value, 10) <= 64 && (key !== 'font-size' || parseInt(value, 10) >= 12))
    if (!allowed) throw new Error(`Unsupported home style for ${key}.`)
    style[key.replace(/-([a-z])/g, (_, letter: string) => letter.toUpperCase())] = value
  }
  return style
}

export type HomeElement = {
  tag: string
  children: (HomeElement | string)[]
  style?: ReturnType<typeof parseStyle>
  destination?: string
  filter?: string
  limit?: number
}

function element(tag: string, rest: string) {
  const node: HomeElement = { tag, children: [] }
  const seen = new Set<string>()
  while (rest.trim()) {
    const attr = /^\s*([a-z]+)="([^"]*)"/.exec(rest)
    if (!attr?.[1] || seen.has(attr[1])) throw new Error(`Invalid attribute on ${tag}.`)
    const [, key = '', value = ''] = attr
    seen.add(key)
    if (tag === 'a' && key === 'href' && /^scope:(code|(?:requests|updates)(?:\/[a-zA-Z0-9_-]{1,128})?|runs(?:\/\d{1,128})?)$/.test(value)) {
      node.destination = value.slice(6)
    } else if (key === 'style' && !components.has(tag)) node.style = parseStyle(value)
    else if (key === 'limit' && ['scope-requests', 'scope-updates', 'scope-runs'].includes(tag) && /^[1-9]$/.test(value)) node.limit = Number(value)
    else if (key === 'filter' && ((tag === 'scope-requests' && value === 'needs-me') || (tag === 'scope-runs' && value === 'failed'))) node.filter = value
    else throw new Error(`Unsupported ${key} on ${tag}.`)
    rest = rest.slice(attr[0].length)
  }
  if (tag === 'a' && !node.destination) throw new Error('Supply a scope: destination.')
  return node
}

export const maxHomeBytes = 32 * 1024

export function parseHome(html: string) {
  if (html.includes('\0') || new TextEncoder().encode(html).length > maxHomeBytes) throw new Error('Use up to 32 KiB without NUL characters.')
  const root: HomeElement = { tag: '', children: [] }
  const stack = [root]
  const seen = new Set<string>()
  let count = 0
  let content = false
  for (const [token] of html.matchAll(/[^<]+|<[^<>]*>|</g)) {
    const parent = stack.at(-1) ?? root
    if (!token.startsWith('<')) {
      if (token.trim()) content = true
      if (token.trim() || textTags.has(parent.tag)) parent.children.push(token)
      continue
    }
    if (token.startsWith('</')) {
      if (stack.length === 1 || token !== `</${parent.tag}>`) throw new Error(`Unexpected ${token}.`)
      stack.pop()
      continue
    }
    if (++count > 512 || stack.length > 10) throw new Error('Use at most 512 elements and 10 levels.')
    const single = token.endsWith('/>')
    const body = token.slice(1, single ? -2 : -1)
    const tag = body.split(/\s/, 1)[0] ?? ''
    if ((textTags.has(parent.tag) && !inline.has(tag)) || (tag === 'a' && stack.some(n => n.tag === 'a'))
      || (tag === 'li') !== ['ul', 'ol'].includes(parent.tag)) throw new Error(`Invalid nesting for ${tag}.`)
    const node = element(tag, body.slice(tag.length))
    if (!single && tags.has(tag)) stack.push(node)
    else if (single && components.has(tag) && !seen.has(tag)) {
      protectControlColors(stack)
      seen.add(tag)
      content = true
    } else if (!single || tag !== 'hr') throw new Error(`Unknown, malformed or duplicate home element ${tag}.`)
    parent.children.push(node)
  }
  if (stack.length !== 1 || !content) throw new Error('Close all tags and include text or a component.')
  return root.children
}
