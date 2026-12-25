import assert from 'node:assert/strict'
import { test } from 'node:test'
import { pageStateViolations } from './page-state-boundary.mjs'

const SHARES_STATE = [
  'let last',
  'var last = null',
  'const cache = {}',
  'const cell = { last: null }\nexport const keep = (value) => { cell.last = value }',
  'const cell = { last: null }\nexport const keep = (value) => { const { ...copy } = cell; const same = cell; same.last = value }',
  'const cell = { last: null }\nexport const keep = (value) => { let same; same = cell; same.last = value }',
  'const cell = { last: null, keep(value) { this.last = value } }',
  'const cache = Object.create(null)',
  'const cache = new Map()',
  'const cache = new Map() as Map<string, string>',
  'const cache = new Map<string, string>([])',
  'const cache = new WeakRef({})',
  'const seen = []',
  'const seen = [] as string[]',
  'const seen = ["first"]\nexport const keep = (value) => { seen.push(value) }',
  'const seen = ["first"]\nexport const keep = (value) => { seen["push"](value) }',
  'const stores = { themes: new Map() }',
  'const stores = [new Map()]',
  'const rows = [{ last: null }]\nexport const keep = (value) => { for (const row of rows) row.last = value }',
  'const next = (() => { let last; return (value) => last = value })()',
  'const remember = createRemember()',
  'class Themes { static last = null }',
  'class Themes { static readonly byRepo = new Map() }',
  'class Themes {}\nexport const keep = (value) => { Themes.last = value }',
  'class Lru { items = new Map() }\nexport const lru = new Lru()',
  'export function load(value) { load.last = value }',
  'export const keep = (value) => { globalThis.last = value }',
  'export const keep = (value) => { Object.assign(globalThis, { value }) }',
  'const host = globalThis as unknown as Record<string, string>\nexport const keep = (value) => { host.last = value }',
  'export const keep = (value) => { process.env.LAST = value }',
  'import { settings } from "./settings"\nexport const keep = (value) => { settings.last = value }',
  'export default {}',
  'export const { last } = { last: {} }',
  'if (process.env.CACHE) { let last }',
  'const themes = await load()',
]

const STAYS_FIXED = [
  'const LIMIT = 4',
  'const NAMES = ["a", "b"] as const\nexport const has = (name) => NAMES.includes(name)',
  'const LABELS = { a: "A", b: { c: ["d"] } }\nexport const label = (name) => LABELS[name]',
  'const KINDS = new Set(["a", "b"])\nexport const known = (kind) => KINDS.has(kind)',
  'const NONE: readonly string[] = []',
  'const NONE: ReadonlySet<number> = new Set()',
  'const NAMES = Object.keys(LABELS).filter(Boolean).sort()',
  'const DATE = new Intl.DateTimeFormat("en-US")',
  'const pages = perPage(() => new Map())\nexport const keep = (key, value) => { pages().set(key, value) }',
  'export const load = createServerFn({ method: "GET" }).handler(() => ({}))',
  'export function collect(values) { const seen = new Set(); for (const value of values) seen.add(value); return seen }',
  'class Failure extends Error { constructor(readonly status: number) { super("failed") } }',
]

test('module values that can carry one viewer into the next page are refused', () => {
  assert.deepEqual(SHARES_STATE.filter((source) => pageStateViolations('src/new.ts', source).length === 0), [])
})

test('fixed module values are left alone', () => {
  assert.deepEqual(STAYS_FIXED.flatMap((source) => pageStateViolations('src/new.ts', source)), [])
})
