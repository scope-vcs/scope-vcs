import assert from 'node:assert/strict'
import test from 'node:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { layOutSkippedWhenIdle } from '../lib/skipped-layout'
import { LongList } from './long-list'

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
