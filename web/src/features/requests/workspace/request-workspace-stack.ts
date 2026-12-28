const REQUEST_STACK_MAX_INDENT = 4
const REQUEST_RAIL_ROWS = 6

type RequestStackGuide = { column: number; dashed: boolean }

export type RequestStackPlacement = {
  depth: number
  guides: RequestStackGuide[]
  elbow: 'parent' | 'elsewhere' | 'chain' | null
  children: boolean
}

type StackRow = {
  item: {
    open_approaches?: number
    request: {
      id: string
      stack_parent: { kind: 'available'; request: { id: string } } | { kind: 'unavailable' } | null
    }
  }
}

export type StackedRequestRow<T> = { row: T; placement: RequestStackPlacement; descendants: T[]; stack: number }

export type RequestStackMember<T> = { row: T; depth: number }

export type VisibleStackedRequestRow<T> = StackedRequestRow<T> & { folded: T[] }

type RequestStackEdge = 'start' | 'middle' | 'end' | 'single'

export type RequestRailRow = { shown: boolean; edge?: RequestStackEdge }

type StackNode<T> = {
  row?: T
  first: number
  children: StackNode<T>[]
}

export function stackRequestRows<T extends StackRow>(rows: T[]): StackedRequestRow<T>[] {
  const rowNodes = rows.map((row, index) => ({ row, first: index, children: [] as StackNode<T>[] }))
  const nodes = new Map<string, StackNode<T>>(rowNodes.map((node) => [node.row.item.request.id, node]))
  const roots: StackNode<T>[] = []
  for (const node of rowNodes) {
    const { row } = node
    const parent = row.item.request.stack_parent
    if (!parent) {
      roots.push(node)
      continue
    }
    const key = parent.kind === 'available'
      ? (nodes.get(parent.request.id)?.row?.item.open_approaches ?? 0) > 1 ? `choice:${parent.request.id}` : parent.request.id
      : `unavailable:${row.item.request.id}`
    let owner = nodes.get(key)
    if (!owner) {
      owner = { first: node.first, children: [] }
      nodes.set(key, owner)
      roots.push(owner)
    }
    owner.children.push(node)
  }
  const placed: StackedRequestRow<T>[] = []
  const seen = new Set<StackNode<T>>()
  let stacks = 0
  const visit = (node: StackNode<T>, stack: number, depth: number, guides: RequestStackGuide[], elbow: RequestStackPlacement['elbow'], last: boolean) => {
    if (seen.has(node)) return
    seen.add(node)
    const indented = depth <= REQUEST_STACK_MAX_INDENT
    const own = depth > 0 && indented && !last ? [...guides, { column: depth - 1, dashed: elbow === 'elsewhere' }] : guides
    const placement = {
      depth: Math.min(depth, REQUEST_STACK_MAX_INDENT),
      guides: own,
      elbow: indented ? elbow : 'chain',
      children: node.children.length > 0,
    } as const
    const entry = node.row && { row: node.row, placement, descendants: [] as T[], stack }
    if (entry) placed.push(entry)
    const start = placed.length
    node.children.forEach((child, index) =>
      visit(child, stack, depth + 1, own, node.row ? 'parent' : 'elsewhere', index === node.children.length - 1),
    )
    if (entry) entry.descendants = placed.slice(start).map(({ row }) => row)
  }
  sortByFirst(roots).forEach((root) => visit(root, stacks++, 0, [], null, true))
  for (const node of nodes.values()) {
    if (node.row && !seen.has(node)) visit(node, stacks++, 0, [], null, true)
  }
  return placed
}

export function foldStackedRequestRows<T extends StackRow>(
  rows: StackedRequestRow<T>[],
  foldedIds: ReadonlySet<string>,
): VisibleStackedRequestRow<T>[] {
  const visible: VisibleStackedRequestRow<T>[] = []
  let hidden = 0
  for (const entry of rows) {
    if (hidden > 0) {
      hidden--
      continue
    }
    const folded = foldedIds.has(entry.row.item.request.id) ? entry.descendants : []
    visible.push({ ...entry, folded })
    hidden = folded.length
  }
  return visible
}

export function requestRailRows<T extends StackRow>(
  rows: VisibleStackedRequestRow<T>[],
  selectedId: string | undefined,
): RequestRailRow[] {
  const shown = rows.filter(
    ({ row, folded }, index) =>
      index < REQUEST_RAIL_ROWS || [row, ...folded].some(({ item }) => item.request.id === selectedId),
  )
  return rows.map((entry) => {
    const index = shown.indexOf(entry)
    return index < 0 ? { shown: false } : { shown: true, edge: stackEdge(entry, shown, index, rows) }
  })
}

function stackEdge<T>(
  current: VisibleStackedRequestRow<T>,
  rows: VisibleStackedRequestRow<T>[],
  index: number,
  allRows: VisibleStackedRequestRow<T>[],
): RequestStackEdge | undefined {
  const { stack, folded } = current
  const before = rows[index - 1]?.stack === stack
  const after = rows[index + 1]?.stack === stack
  if (before) return after ? 'middle' : 'end'
  if (after) return 'start'
  const stacked = folded.length > 0 || allRows.some((entry) => entry !== current && entry.stack === stack)
  return stacked ? 'single' : undefined
}

export function requestStackMembers<T extends StackRow>(
  rows: StackedRequestRow<T>[],
  requestId: string,
): RequestStackMember<T>[] {
  const stack = rows.find(({ row }) => row.item.request.id === requestId)?.stack
  const members = rows.filter((entry) => entry.stack === stack)
  if (members.length < 2) return []
  const top = Math.min(...members.map(({ placement }) => placement.depth))
  return members.map(({ row, placement }) => ({ row, depth: placement.depth - top }))
}

function sortByFirst<T>(nodes: StackNode<T>[]): StackNode<T>[] {
  for (const node of nodes) {
    sortByFirst(node.children)
    node.first = Math.min(node.first, ...node.children.map((child) => child.first))
  }
  return nodes.sort((left, right) => left.first - right.first)
}
