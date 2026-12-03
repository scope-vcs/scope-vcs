import assert from 'node:assert/strict'
import test from 'node:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { DependencyCheckDetailsBody } from './repository-dependency-check-view'
import { repoViews } from '../../api/repo-views'
import type { DependencyCheckDetails } from './repository-dependency-model'

const details: DependencyCheckDetails = {
  coverage: 'Checked main at a71c9f2 · 2 JS/TS files analyzed.',
  report: {
    analyzed_file_count: 2,
    analyzer_version: '1',
    commit_oid: 'a71c9f2',
    findings: [
      {
        exposed_views: ['public', 'contractors'],
        severity: 'Anyone',
        source_label: 'public',
        source_path: 'src/app.ts',
        target_label: 'partners',
        target_path: 'partners/auth.ts',
      },
      {
        exposed_views: ['partners'],
        severity: 'Assigned',
        source_label: 'partners',
        source_path: 'partners/auth.ts',
        target_label: 'contractors',
        target_path: 'contractors/rates.ts',
      },
    ],
    gaps: [{ path: '.', reason: 'analyzer output exceeded its limit' }],
    crossing_count: 7,
    affected_source_count: 2,
    anyone_crossing_count: 1,
    unsupported_files: [],
  },
}

test('names each crossing by its views, marks anyone crossings, and leaves the repository gap non-navigable', () => {
  const html = renderToStaticMarkup(createElement(DependencyCheckDetailsBody, {
    details,
    onSelectFilePath: () => undefined,
    views: repoViews([
      { id: 'public', name: 'Public', includes: [], readers: 'anyone' },
      { id: 'maintainers', name: 'Maintainers', includes: 'all', readers: 'assigned' },
      { id: 'partners', name: 'Partners', includes: ['public'], readers: 'assigned' },
      { id: 'contractors', name: 'Contractors', includes: ['public'], readers: 'assigned' },
    ]),
  }))

  assert.match(html, /<button[^>]*>.*Public file.*src\/app\.ts.*<\/button>/)
  assert.match(html, /<button[^>]*>.*Partners file.*text-danger-strong">partners\/auth\.ts.*<\/button>.*Hidden from Public, Contractors/)
  assert.match(html, /<button[^>]*>.*Contractors file.*text-warning-strong">contractors\/rates\.ts.*<\/button>.*Hidden from Partners/)
  assert.match(html, /Showing the first 2 of 7 imports/)
  assert.match(html, /Repository.*analyzer output exceeded its limit/)
  assert.equal((html.match(/<button /g) ?? []).length, 4)
})
