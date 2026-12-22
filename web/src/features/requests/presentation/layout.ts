import { layoutColor, protectControlColors } from '../../repo-detail/home-layout-colors'
import type { RequestPresentation } from '../../../api/types.generated'
import { sharedLayoutComponents } from '../../repo-detail/shared-layout-components'

const components = ['title', 'author', 'status', 'checks', 'merge', 'changes', 'description', 'feedback', 'discussion', ...sharedLayoutComponents] as const
export type ComponentName = typeof components[number]
type Container = { tag: string; children: LayoutNode[]; style?: Record<string, string> }
export type LayoutNode = string | Container | { component: ComponentName } | { visual: string } | { media: string }
const tags = new Set('section article main div header footer h1 h2 h3 p small strong em ul ol li'.split(' '))
const textTags = new Set(['h1', 'h2', 'h3', 'p', 'small', 'strong', 'em'])

function parseColors(input: string) {
  const style: Record<string, string> = {}
  for (const pair of input.split(';')) {
    if (!pair.trim()) continue
    const [key, value, extra] = pair.split(':').map(s => s.trim())
    if ((key !== 'color' && key !== 'background-color') || !value || extra !== undefined) {
      throw new Error('Only color and background-color are allowed.')
    }
    const property = key === 'color' ? 'color' : 'backgroundColor'
    if (style[property]) throw new Error(`Duplicate ${key}.`)
    style[property] = layoutColor(value, key === 'background-color')
  }
  if (!style.color && !style.backgroundColor) throw new Error('Supply a theme color.')
  return style
}

export function parseLayout({ html, visuals }: RequestPresentation) {
  if (html.includes('\0') || Object.values(visuals).some(s => s.includes('\0'))) {
    throw new Error('Remove NUL characters from the presentation.')
  }
  const bytes = (s: string) => new TextEncoder().encode(s).length
  if (bytes(html) > 32768 || Object.keys(visuals).length > 4 ||
      Object.values(visuals).reduce((n, s) => n + bytes(s), 0) > 262144) {
    throw new Error('Use at most 32 KiB of layout and four visuals totaling 256 KiB.')
  }
  const root: Container = { tag: '', children: [] }
  const stack = [root]
  const seen = new Set<string>()
  let count = 0
  let content = false
  for (const match of html.matchAll(/[^<]+|<[^>]*>|</g)) {
    const [token] = match
    const parent = stack.at(-1) ?? root
    if (!token.startsWith('<')) {
      if (token.trim()) content = true
      if (token.trim() || textTags.has(parent.tag)) parent.children.push(token)
      continue
    }
    if (token.startsWith('</')) {
      if (stack.length === 1 || token !== `</${parent.tag}>`) throw new Error(`Unexpected ${token}`)
      stack.pop()
      continue
    }
    if (++count > 512 || stack.length > 10) throw new Error('Use at most 512 elements and 10 levels.')
    const paired = /^<([a-z0-9]+)(?:\s+style="([^"]*)")?>$/.exec(token)
    const tag = paired?.[1] ?? ''
    if (textTags.has(parent.tag) && !['strong', 'em', 'small'].includes(tag)) {
      throw new Error(`Move ${token} outside the text element.`)
    }
    if (tag === 'li' && !['ul', 'ol'].includes(parent.tag)) {
      throw new Error('Place list items directly inside a list.')
    }
    if (tags.has(tag)) {
      const node: Container = { tag, children: [] }
      if (paired?.[2] !== undefined) node.style = parseColors(paired[2])
      parent.children.push(node)
      stack.push(node)
    } else if (/^<hr\s*\/>$/.test(token)) {
      parent.children.push({ tag: 'hr', children: [] })
    } else {
      const name = /^<scope-([a-z]+)\s*\/>$/.exec(token)?.[1]
      const visual = /^<scope-visual name="([a-z0-9_-]{1,48})"\s*\/>$/.exec(token)?.[1]
      const media = /^<scope-media id="([A-Za-z0-9._-]{1,128})"\s*\/>$/.exec(token)?.[1]
      const component = components.find(c => c === name)
      if (component) {
        parent.children.push({ component })
      } else if (visual && Object.hasOwn(visuals, visual) && visuals[visual]?.trim()) {
        parent.children.push({ visual })
      } else if (media) {
        parent.children.push({ media })
      } else throw new Error(`Unknown tag or missing visual at ${token.slice(0, 80)}`)
      protectControlColors(stack)
      const id = component ?? (media ? 'media:' + media : 'visual:' + visual)
      if (seen.has(id)) throw new Error(`Remove duplicate ${token}`)
      seen.add(id)
      content = true
    }
  }
  if (stack.length !== 1) throw new Error(`Missing </${stack.at(-1)?.tag}>`)
  if (!content) throw new Error('Add text or a component.')
  if (Object.keys(visuals).some(key => !seen.has('visual:' + key))) throw new Error('Remove unreferenced visuals.')
  return { nodes: root.children, has: (component: ComponentName) => seen.has(component) }
}
