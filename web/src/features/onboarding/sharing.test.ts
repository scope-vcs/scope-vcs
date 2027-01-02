import assert from 'node:assert/strict'
import test from 'node:test'
import { repoViews } from '../../api/repo-views'
import { assignZone, filesInView, importChoices, matchingChoices, previewMatches, selectablePaths, simpleRules, starterZones, zoneOf } from './sharing'

const files = ['/sdk/main.ts', '/sdk/dev/key', '/sdk/dev/test', '/sdk-old/key', '/.scope/config'].map(path => ({ path, label: 'private' }))
const zones = ['public', 'team', 'private']
const views = repoViews({ zones, views: [
  { id: 'public', name: 'Public', zones: ['public'], readers: 'anyone' },
  { id: 'private', name: 'Full', zones: 'all', readers: 'assigned' },
  { id: 'team', name: 'Team', zones: ['team', 'public'], readers: 'assigned' },
] })

test('one zone per file, several zones per view, only the full view gets everything', () => {
  assert.deepEqual(starterZones(views, 'private'), zones)
  assert.equal(starterZones(views, 'team'), null)
  const assigned = zones.map(label => ({ path: '/' + label, label }))
  assert.deepEqual(filesInView(assigned, views, 'public'), assigned.slice(0, 1))
  assert.deepEqual(filesInView(assigned, views, 'team'), assigned.slice(0, 2))
  assert.deepEqual(filesInView(assigned, views, 'private'), assigned)
})

test('moving a subfolder preserves siblings but never adds future siblings or similarly named paths', () => {
  const selected = assignZone(new Map([['/sdk/**', 'public']]), '/sdk/dev/**', 'team', 'private', files)
  assert.deepEqual(selected, new Map([['/sdk/main.ts', 'public'], ['/sdk/dev/**', 'team']]))
  assert.equal(zoneOf(selected, '/sdk/next', 'private'), 'private')
  assert.equal(zoneOf(selected, '/sdk/dev/next', 'private'), 'team')
  assert.equal(zoneOf(selected, '/sdk-old/key', 'private'), 'private')
  const folder = assignZone(selected, '/sdk/**', 'team', 'private', files)
  assert.deepEqual(folder, new Map([['/sdk/**', 'team']]))
  assert.deepEqual(assignZone(folder, '/sdk/dev/key', 'private', 'private', files), new Map([['/sdk/main.ts', 'team'], ['/sdk/dev/test', 'team']]))
})

test('existing exceptions and rules for missing files cannot be replaced by the simple picker', () => {
  const valid = selectablePaths(files)
  for (const rule of [{ path: '/sdk/dev/key', zone: 'private' }, { path: '/sdk/dev/**', zone: 'team' }, { path: '/future/**', zone: 'public' }, { path: '/.scope/config', zone: 'public' }]) {
    assert.equal(simpleRules({ default: 'private', rules: [{ path: '/sdk/**', zone: 'public' }, rule] }, valid, zones), null)
  }
})

test('preview must match every zone, including files only the team will see', () => {
  const change = { path: '/sdk/main.ts', before_zone: 'private', after_zone: 'team', history_only: false, gained: [], lost: [] }
  const rules = { default: 'private', rules: [] }
  const preview = { before: rules, after: rules, preview_id: 'example', can_publish: true, require_independent_review: false, changes: [change] }
  const selected = [{ path: change.path, label: 'team' }, ...files.slice(1)]
  assert.equal(previewMatches(preview, files, selected), true)
  assert.equal(previewMatches(preview, [...files, { path: '/old', label: 'public' }], selected), false)
  assert.equal(previewMatches({ ...preview, changes: [{ ...change, after_zone: 'public' }] }, files, selected), false)
  assert.equal(previewMatches({ ...preview, changes: [change, { ...change, path: '/sdk/new' }] }, files, selected), false)
})

test('import drafts match the finished snapshot and never overwrite existing rules', () => {
  const choices = importChoices(['/README.md', '/sdk/**', '/.scope/**', '/docs/**', '/a/b', '/foo*', '/.github/**'])
  assert.deepEqual(choices, ['/docs/**', '/sdk/**', '/.github/**', '/README.md'])
  const draft = new Map([['/docs/**', 'public'], ['/sdk/**', 'team'], ['/sdk-old/**', 'missing']])
  const base = { default: 'private', rules: [] }
  const valid = selectablePaths(files)
  assert.deepEqual([...matchingChoices(draft, base, valid, zones)], [['/sdk/**', 'team']])
  assert.equal(matchingChoices(draft, { ...base, rules: [{ path: '/sdk/**', zone: 'public' }] }, valid, zones).size, 0)
  assert.equal(matchingChoices(draft, { ...base, default: 'public' }, valid, zones).size, 0)
})
