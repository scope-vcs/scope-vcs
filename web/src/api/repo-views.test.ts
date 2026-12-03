import assert from 'node:assert/strict'
import test from 'node:test'
import { parseViewId, repoViews } from './repo-views'
import type { ViewDefinition } from './types.generated'

const definitions: ViewDefinition[] = [
  { id: 'public', name: 'Public', zones: ['public'], readers: 'anyone' },
  { id: 'private', name: 'Private', zones: 'all', readers: 'assigned' },
  { id: 'frontend', name: 'Frontend', zones: ['public', 'web', 'shared'], readers: 'assigned' },
  { id: 'backend', name: 'Backend', zones: ['public', 'api', 'shared'], readers: 'assigned' },
  { id: 'lead', name: 'Lead', zones: ['public', 'web', 'api', 'shared'], readers: 'assigned' },
  { id: 'partner', name: 'Partner', zones: ['web', 'shared', 'public'], readers: 'assigned' },
]
const zones = ['public', 'private', 'web', 'api', 'shared']
const views = repoViews({ zones, views: definitions })

test('readers see views whose zones are a strict subset of theirs, in definition order', () => {
  assert.deepEqual(views.readableBy('public').map((view) => view.id), ['public'])
  assert.deepEqual(views.readableBy('frontend').map((view) => view.id), ['public', 'frontend'])
  assert.deepEqual(views.readableBy('lead').map((view) => view.id), ['public', 'frontend', 'backend', 'lead', 'partner'])
  assert.deepEqual(
    views.readableBy('private').map((view) => view.id),
    ['public', 'private', 'frontend', 'backend', 'lead', 'partner'],
  )
})

test('may-read refuses overlapping, equal, full and unknown views', () => {
  assert.equal(views.mayRead('frontend', 'backend'), false)
  assert.equal(views.mayRead('frontend', 'partner'), false)
  assert.equal(views.mayRead('lead', 'private'), false)
  assert.equal(views.mayRead('private', 'missing'), false)
  assert.equal(views.mayRead('missing', 'public'), false)
})

test('zones are named after a same-named view and classified by their readers', () => {
  assert.equal(views.zoneName('public'), 'Public')
  assert.equal(views.zoneName('shared'), 'shared')
  assert.equal(views.zoneKind('public'), 'anyone')
  assert.equal(views.zoneKind('private'), 'full')
  assert.equal(views.zoneKind('shared'), 'custom')
  assert.equal(views.full, 'private')
  assert.equal(views.anyone, 'public')
  assert.deepEqual(views.zonesOf('backend'), ['public', 'api', 'shared'])
  assert.equal(views.zonesOf('private'), 'all')
})

test('a repository without an anyone view has no anonymous view', () => {
  const closed = repoViews({ zones, views: definitions.filter((view) => view.readers !== 'anyone') })
  assert.equal(closed.anyone, null)
  assert.equal(closed.zoneKind('public'), 'custom')
  assert.equal(closed.mayRead('frontend', 'public'), false)
})

test('view ids follow the domain grammar', () => {
  assert.equal(parseViewId('agent_2'), 'agent_2')
  assert.throws(() => parseViewId('Agent'))
  assert.throws(() => parseViewId('2agent'))
  assert.throws(() => parseViewId(''))
  assert.throws(() => parseViewId(undefined))
})
