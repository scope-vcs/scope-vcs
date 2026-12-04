import assert from 'node:assert/strict'
import test from 'node:test'
import type { RepositoryDependencyCheckResponse } from '../../api/types.generated'
import { dependencyCheckPresentation } from './repository-dependency-model'

type Report = NonNullable<RepositoryDependencyCheckResponse['report']>

function anyoneFinding(target_path: string): Report['findings'][number] {
  return {
    exposed_views: ['public'],
    severity: 'Anyone',
    source_label: 'public',
    source_path: 'src/app.ts',
    target_label: 'private',
    target_path,
  }
}

const leakingReport: Report = {
  analyzed_file_count: 4,
  analyzer_version: '1',
  commit_oid: 'a71c9f2e817d',
  findings: [
    anyoneFinding('internal/auth.ts'),
    anyoneFinding('internal/billing.ts'),
  ],
  gaps: [],
  crossing_count: 2,
  affected_source_count: 1,
  anyone_crossing_count: 2,
  unsupported_files: ['src/main.rs'],
}
const clearReport: Report = { ...leakingReport, findings: [], crossing_count: 0, affected_source_count: 0, anyone_crossing_count: 0 }
const incompleteReport: Report = {
  ...clearReport,
  gaps: [{ path: 'src/loader.ts', reason: 'variable import target' }],
}

function present(
  overrides: Partial<RepositoryDependencyCheckResponse> | null,
  { refreshError = null, refreshing = false }: { refreshError?: string | null; refreshing?: boolean } = {},
) {
  return dependencyCheckPresentation({
    refreshError,
    refreshing,
    response: overrides && { error: null, report: leakingReport, status: 'Ready', ...overrides },
  })
}

test('files importing files their readers cannot see are a leak with every finding retained', () => {
  const presentation = present({})
  assert.equal(presentation.kind, 'leak')
  assert.equal(presentation.label, "1 file imports files some readers can't see; 2 imports break an open view")
  assert.equal(presentation.meta, 'JS/TS only')
  assert.equal(presentation.details.report.findings.length, 2)
  assert.equal(
    presentation.details.coverage,
    'Checked main at a71c9f2 · 4 JS/TS files analyzed. 1 other source file was not checked.',
  )
})

test('assigned-view crossings are a leak without claiming anyone can see them', () => {
  const presentation = present({
    report: {
      ...leakingReport,
      affected_source_count: 2,
      anyone_crossing_count: 0,
      findings: [
        { ...anyoneFinding('contractors/b.ts'), severity: 'Assigned', exposed_views: ['partners'] },
        { ...anyoneFinding('partners/c.ts'), severity: 'Assigned', exposed_views: ['contractors'], source_path: 'contractors/b.ts' },
      ],
    },
  })
  assert.equal(presentation.kind, 'leak')
  assert.equal(presentation.label, "2 files import files some readers can't see")
})

test('a leak stays visible while its report updates or fails to refresh', () => {
  const states = [
    { overrides: {}, refresh: { refreshing: true }, meta: 'Updating…' },
    { overrides: { status: 'Updating' as const }, refresh: {}, meta: 'Updating…' },
    { overrides: {}, refresh: { refreshError: 'request failed' }, meta: 'Update failed' },
  ]
  for (const { overrides, refresh, meta } of states) {
    const presentation = present(overrides, refresh)
    assert.equal(presentation.kind, 'leak')
    assert.equal(presentation.meta, meta)
    assert.match(presentation.details.coverage, /^Showing main at a71c9f2.*These results may have changed\.$/)
  }
})

test('an incomplete zero-finding report is a status with its gaps, never hidden as clear', () => {
  const presentation = present({ report: incompleteReport })
  assert.equal(presentation.kind, 'status')
  assert.equal(presentation.label, 'Dependency check incomplete')
  assert.deepEqual(presentation.details?.report.gaps, incompleteReport.gaps)
})

test('a failed check surfaces server error text and keeps the last clear report when one exists', () => {
  assert.deepEqual(present({ report: null, status: 'Failed' }), {
    details: null,
    kind: 'status',
    label: 'Dependency check unavailable',
  })
  assert.deepEqual(
    present({
      error: 'Dependency check cannot analyze this commit. It runs again when the repository changes.',
      report: null,
      status: 'Failed',
    }),
    {
      details: null,
      kind: 'status',
      label: 'Dependency check cannot analyze this commit. It runs again when the repository changes.',
    },
  )
  assert.deepEqual(present(null, { refreshError: 'request failed' }), {
    details: null,
    kind: 'status',
    label: 'Dependency check unavailable',
  })
  const stale = present({ report: clearReport }, { refreshError: 'request failed' })
  assert.equal(stale.kind, 'status')
  assert.equal(stale.label, 'Dependency check unavailable')
  assert.equal(stale.details?.report, clearReport)
  const staleServerFailure = present({
    error: 'Dependency check cannot analyze this commit. It runs again when the repository changes.',
    report: clearReport,
    status: 'Failed',
  })
  assert.equal(staleServerFailure.kind, 'status')
  assert.equal(
    staleServerFailure.label,
    'Dependency check cannot analyze this commit. It runs again when the repository changes.',
  )
  assert.equal(staleServerFailure.details?.report, clearReport)
})

test('clear, updating-clear, first-run, and unsupported checks stay hidden', () => {
  assert.deepEqual(present({ report: clearReport }), { kind: 'hidden' })
  assert.deepEqual(present({ report: clearReport }, { refreshing: true }), { kind: 'hidden' })
  assert.deepEqual(present(null), { kind: 'hidden' })
  assert.deepEqual(present({ report: null, status: 'Pending' }), { kind: 'hidden' })
  assert.deepEqual(present({ status: 'Unsupported' }), { kind: 'hidden' })
})
