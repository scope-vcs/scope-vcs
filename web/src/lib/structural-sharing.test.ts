import assert from 'node:assert/strict'
import test from 'node:test'
import { deepEqual, replaceEqualDeep } from './structural-sharing'

test('an equal refresh keeps the previous value', () => {
  const previous = { pages: { active: { requests: [{ id: 'a', tags: ['x'] }], next_cursor: null } } }
  assert.equal(replaceEqualDeep(previous, structuredClone(previous)), previous)
})

test('a partial change keeps every unchanged branch', () => {
  const previous = { requests: [{ id: 'a', title: 'A' }, { id: 'b', title: 'B' }], total: 2 }
  const next = replaceEqualDeep(previous, { requests: [{ id: 'a', title: 'A' }, { id: 'b', title: 'Bee' }], total: 2 })
  assert.notEqual(next, previous)
  assert.equal(next.requests[0], previous.requests[0])
  assert.notEqual(next.requests[1], previous.requests[1])
  assert.deepEqual(next.requests[1], { id: 'b', title: 'Bee' })
})

test('added, removed, and retyped fields are not mistaken for equal values', () => {
  const previous: Record<string, unknown> = { a: 1, b: undefined }
  assert.notEqual(replaceEqualDeep(previous, { a: 1, c: undefined }), previous)
  assert.notEqual(replaceEqualDeep([1, 2], [1, 2, 3]), [1, 2])
  assert.deepEqual(replaceEqualDeep({ a: [1] }, { a: { 0: 1 } }), { a: { 0: 1 } })
  const date = new Date(0)
  assert.equal(replaceEqualDeep(new Date(0), date), date, 'non-plain objects are replaced')
  assert.equal(replaceEqualDeep(null, { a: 1 }).a, 1)
})

test('deep equality compares plain data structurally and everything else by identity', () => {
  const run = () => {}
  assert.equal(deepEqual({ a: [1, { b: run }] }, { a: [1, { b: run }] }), true)
  assert.equal(deepEqual({ a: [1, { b: run }] }, { a: [1, { b: () => {} }] }), false)
  assert.equal(deepEqual({ a: 1 }, { a: 1, b: 2 }), false)
  assert.equal(deepEqual({ a: undefined }, { b: undefined }), false)
  assert.equal(deepEqual([1, 2], [1, 3]), false)
  assert.equal(deepEqual(Number.NaN, Number.NaN), true)
  assert.equal(deepEqual(new Set([1]), new Set([1])), false)
})
