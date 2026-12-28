import assert from 'node:assert/strict'
import test from 'node:test'
import { createElement, type ReactNode } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { buildMarkdownComponents, MarkdownAnchor } from '../../components/markdown-components'
import { drawSafeMarkdown } from '../../components/safe-markdown'
import { requestMarkdownComponents } from '../requests/discussion/request-markdown-components'
import { drawMarkdown } from './draw-markdown'
import type { DrawnNode } from './markdown-drawing'

const attachment = (id: string, label: string) => createElement('button', { title: label }, id)
const shown = (node: DrawnNode): ReactNode => typeof node === 'string' ? node
  : 'attachment' in node ? attachment(node.attachment, node.label)
    : createElement(node.tag, node.props, ...node.children.map(shown))

test('a text drawn elsewhere has every word, link and attachment where the page would put it', () => {
  const source = [
    '![top](/request-attachments/one)', '# Title', 'See [the **clip**](/request-attachments/two) and [a link](/acme/app).[^1]',
    '| a | b |\n|:-:|-|\n| ![cell](/request-attachments/one) | <b>x</b> |', '- [ ] task\n- ![deep](&#47;request-attachments/three)', '![left out](https://example.com/x.png)', '[^1]: note',
  ].join('\n\n')
  const components = requestMarkdownComponents(buildMarkdownComponents('compact', MarkdownAnchor), attachment)
  const inPlace = renderToStaticMarkup(drawSafeMarkdown(source, { components })).replaceAll(' node="[object Object]"', '')
  const drawing = drawMarkdown({ source })
  assert.ok(drawing.kind === 'drawn')
  const elsewhere = drawing.parts.map((part) => 'html' in part ? part.html : renderToStaticMarkup(shown(part.node))).join('')
  assert.equal(elsewhere, inPlace)
  assert.deepEqual(drawing.attachments, [['one', 'top'], ['two', 'the '], ['three', 'deep']])
})
