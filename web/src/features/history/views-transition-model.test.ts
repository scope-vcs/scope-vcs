import assert from 'node:assert/strict'
import test from 'node:test'
import type { HistoryVisibilityChangeResponse, ViewDefinition, Views } from '../../api/types.generated'
import { transitionPathLabel, viewsTransitionChanges } from './views-transition-model'

const publicView: ViewDefinition = { id: 'public', name: 'Public', zones: ['public'], readers: 'anyone' }
const privateView: ViewDefinition = { id: 'private', name: 'Private', zones: 'all', readers: 'assigned' }
const agent: ViewDefinition = { id: 'agent', name: 'Agent', zones: ['agent', 'public'], readers: 'assigned' }
const design: ViewDefinition = { id: 'design', name: 'Design', zones: ['design'], readers: 'assigned' }
const builtin: Views = { zones: ['public', 'private'], views: [publicView, privateView] }

test('a transition lists added, renamed, re-zoned and removed views and labels by name', () => {
  assert.deepEqual(
    viewsTransitionChanges({
      before: builtin,
      after: { zones: [...builtin.zones, 'agent'], views: [publicView, privateView, agent] },
    }),
    ['Added label Agent', 'Added Agent, showing Agent, Public'],
  )
  assert.deepEqual(
    viewsTransitionChanges({
      before: { zones: [...builtin.zones, 'agent', 'design'], views: [publicView, privateView, agent, design] },
      after: {
        zones: [...builtin.zones, 'agent', 'design'],
        views: [publicView, privateView, { ...agent, name: 'Bots', zones: ['agent', 'design'] }],
      },
    }),
    ['Renamed Agent to Bots', 'Bots now shows Design', 'Bots no longer shows Public', 'Removed Design'],
  )
})

test('a transition reports reader changes and nothing for unchanged views', () => {
  assert.deepEqual(
    viewsTransitionChanges({
      before: builtin,
      after: { ...builtin, views: [{ ...publicView, readers: 'assigned' }, privateView] },
    }),
    ['Public is now readable only by assigned members'],
  )
  assert.deepEqual(viewsTransitionChanges({ before: builtin, after: builtin }), [])
})

test('paths that only crossed a view boundary say whether they entered or left', () => {
  const change = (kind: 'Added' | 'Deleted' | null, newLabel = 'public') => ({
    id: 'change',
    path: '/src/main.rs',
    old_label: 'public',
    new_label: newLabel,
    file: kind && { path: '/src/main.rs', kind, old_mode: null, new_mode: null, old_oid: null, new_oid: null, label: 'public' },
  }) satisfies HistoryVisibilityChangeResponse
  assert.equal(transitionPathLabel(change('Added'), 'Agent'), 'Entered Agent')
  assert.equal(transitionPathLabel(change('Deleted'), 'Agent'), 'Left Agent')
  assert.equal(transitionPathLabel(change('Added', 'agent'), 'Agent'), null)
})
