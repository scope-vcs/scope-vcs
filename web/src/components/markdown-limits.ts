import type { UrlTransform } from 'react-markdown'

type MarkdownNode = {
  align?: unknown
  alt?: string | null
  children?: MarkdownNode[]
  identifier?: string
  position?: { end: { offset?: number } }
  title?: string | null
  type: string
  url?: string
  value?: string
}

const MAX_FILLED_CELLS = 10_000
const MAX_NESTING = 100
const MIN_REPEATED_ADDRESS_LENGTH = 100_000
const MIN_FINISHED_ADDRESS_LENGTH = 1_000_000
const FINISHED_ADDRESS_LENGTH_PER_CHARACTER = 4
const HOLDS_ONLY_ROWS_OR_ITEMS = new Set(['list', 'table', 'tableRow'])

export function limitMarkdown(this: { data: () => object }) {
  const data: { fromMarkdownExtensions?: unknown[] } = this.data()
  data.fromMarkdownExtensions = [...data.fromMarkdownExtensions ?? [], { transforms: [limitShape, limitRepeatedAddresses] }]
}

function limitShape(tree: MarkdownNode) {
  let room = MAX_FILLED_CELLS
  for (const [node, depth] of markdownNodes(tree)) {
    if (!node.children) continue
    if (depth >= MAX_NESTING && !HOLDS_ONLY_ROWS_OR_ITEMS.has(node.type)) {
      node.children = [{ type: 'text', value: plainText(node) }]
    } else if (node.type === 'table' && Array.isArray(node.align)) {
      const columns = node.align.length
      const missing = node.children.reduce((cells, row) => cells + Math.max(columns - (row.children?.length ?? 0), 0), 0)
      if (missing > room) node.align = null
      else room -= missing
    }
  }
}

function limitRepeatedAddresses(tree: MarkdownNode) {
  const lengths = new Map<string, number>()
  for (const [{ identifier, title, type, url }] of markdownNodes(tree)) {
    const id = identifier?.toUpperCase()
    if (type === 'definition' && id && !lengths.has(id)) lengths.set(id, (url?.length ?? 0) + (title?.length ?? 0))
  }
  let room = Math.max(MIN_REPEATED_ADDRESS_LENGTH, tree.position?.end.offset ?? 0)
  for (const [node] of markdownNodes(tree)) {
    if (node.type !== 'linkReference' && node.type !== 'imageReference') continue
    const length = lengths.get(node.identifier?.toUpperCase() ?? '') ?? 0
    if (length > room) node.identifier = ''
    else room -= length
  }
}

export function limitAddresses(source: string, transform: UrlTransform): UrlTransform {
  let room = Math.max(MIN_FINISHED_ADDRESS_LENGTH, source.length * FINISHED_ADDRESS_LENGTH_PER_CHARACTER)
  return (...address) => {
    const finished = transform(...address) ?? ''
    if (finished.length > room) return ''
    room -= finished.length
    return finished
  }
}

export function* markdownNodes<Node extends { children?: Node[] }>(tree: Node): Generator<[node: Node, depth: number]> {
  const waiting: [Node, number][] = [[tree, 0]]
  for (let next = waiting.pop(); next; next = waiting.pop()) {
    yield next
    const [node, depth] = next
    for (const child of [...node.children ?? []].reverse()) waiting.push([child, depth + 1])
  }
}

function plainText(node: MarkdownNode) {
  return [...markdownNodes(node)].map(([{ alt, value }]) => value ?? alt).filter(Boolean).join(' ')
}
