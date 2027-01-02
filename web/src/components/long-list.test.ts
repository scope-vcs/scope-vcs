import assert from 'node:assert/strict'
import test from 'node:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { layOutSkippedWhenIdle } from '../lib/skipped-layout'
import { LongList, PagedFileList } from './long-list'

test('a long list keeps every row in order, and rows skipped at first are all laid out for screen readers', (t) => {
  const rows = Array.from({ length: 250 }, (_, index) => `file ${index}`)
  const html = renderToStaticMarkup(createElement(LongList<string>, {
    className: '',
    renderRow: (row) => row,
    rowClassName: '',
    rowKey: (row) => row,
    rows,
  }))
  assert.deepEqual(Array.from(html.matchAll(/role="listitem">([^<]+)</g), ([, row]) => row), rows)

  const idle: Array<() => void> = []
  Object.assign(globalThis, { window: { requestIdleCallback: (run: () => void) => idle.push(run) } })
  t.after(() => Reflect.deleteProperty(globalThis, 'window'))
  const blocks = () => Array.from({ length: 3 }, () => ({ style: { contentVisibility: '' } }) as HTMLElement)
  const runIdle = () => { while (idle.length > 0) idle.shift()?.() }
  const laidOut = blocks()
  layOutSkippedWhenIdle(laidOut)
  runIdle()
  assert.deepEqual(laidOut.map(({ style }) => style.contentVisibility), ['visible', 'visible', 'visible'])

  const left = blocks()
  layOutSkippedWhenIdle(left)()
  runIdle()
  assert.deepEqual(left.map(({ style }) => style.contentVisibility), ['', '', ''])
})

test('file previews only mount the first page and keep short lists free of controls', () => {
  const render = (size: number) => renderToStaticMarkup(createElement(PagedFileList<{ path: string }>, {
    className: '',
    renderRow: row => row.path,
    rowClassName: '',
    rowKey: row => row.path,
    rows: Array.from({ length: size }, (_, i) => ({ path: '/file-' + i })),
  }))
  assert.doesNotMatch(render(100), /type="search"/)
  const html = render(101)
  assert.match(html, /type="search"/)
  assert.match(html, /1–100 of 101/)
  assert.equal(html.match(/role="listitem"/g)?.length, 100)
  assert.doesNotMatch(html, /file-100/)
})
