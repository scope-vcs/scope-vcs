import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { test } from 'node:test'
import { type HomeElement, parseHome } from './repo-detail/home-layout'
import { type LayoutNode, parseLayout } from './requests/presentation/layout'

type LayoutCase = {
  name: string
  page: 'home' | 'request'
  html: string
  visuals?: Record<string, string>
} & ({ accept: true; controls: string[] } | { accept: false })

function controls(nodes: (HomeElement | LayoutNode)[]): string[] {
  return nodes.flatMap(node => {
    if (typeof node === 'string') return []
    if ('component' in node) return [`scope-${node.component}`]
    if ('visual' in node) return [`visual:${node.visual}`]
    if ('media' in node) return [`media:${node.media}`]
    if ('destination' in node) return [`scope:${node.destination}`]
    if (node.tag.startsWith('scope-')) return [node.tag]
    return controls(node.children)
  })
}

const fixtures = resolve(__dirname, '../../../../crates/scope-api-contract/tests/page-layouts.json')
const cases = JSON.parse(readFileSync(fixtures, 'utf8')) as LayoutCase[]
for (const example of cases) {
  const { name, page, html, visuals = {} } = example
  test(`${page} preview agrees with publishing: ${name}`, () => {
    const parse = () => page === 'home' ? parseHome(html) : parseLayout({ html, visuals }).nodes
    if (example.accept) assert.deepEqual(controls(parse()), example.controls)
    else assert.throws(parse)
  })
}
