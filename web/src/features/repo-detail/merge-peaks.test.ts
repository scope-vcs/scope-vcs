import assert from 'node:assert/strict'
import test from 'node:test'
import { mergeLandscape, mergeRefreshWindow, nearestDay } from './merge-peaks'

const dates = Array.from({ length: 35 }, (_, day) => new Date(Date.UTC(2026, 9, 19 + day)).toISOString().slice(0, 10))
const quiet = Object.fromEntries(dates.map(date => [date, 0]))

test('five rolling weeks keep quiet days and each date during the clock change', () => {
  const weeks = mergeLandscape({ ...quiet, '2026-11-01': 8, '2026-11-02': 7 })
  assert.ok(weeks)
  assert.deepEqual(weeks.map(week => week.total), [0, 8, 7, 0, 0])
  assert.deepEqual(weeks.flatMap(week => week.days.map(day => day.date)), dates)
  assert.equal(mergeLandscape({}), null)
})

test('overnight retries continue through an outage and stop when Central dates catch up', () => {
  const midnight = Date.parse('2026-11-02T06:00:00Z') / 1000
  const stale = (seconds: number) => mergeRefreshWindow('2026-11-01', midnight + seconds)
  assert.equal(stale(-1), null)
  assert.notEqual(stale(0), null)
  assert.equal(stale(15), stale(0))
  assert.notEqual(stale(300), stale(0))
  assert.notEqual(stale(600), stale(300))
  assert.equal(mergeRefreshWindow('2026-11-02', midnight + 900), null)
})

test('a chart tap picks the nearest ridge at that weekday, including the edges', () => {
  const weeks = mergeLandscape(quiet)
  assert.ok(weeks)
  for (const week of weeks) {
    assert.ok(!week.curve.includes('NaN'))
    for (const day of week.days) assert.equal(nearestDay(weeks, day.x + 2, day.y - 5), day.date)
  }
  assert.equal(nearestDay(weeks, 0, 0), dates[0])
  assert.equal(nearestDay(weeks, 680, 385), dates.at(-1))
})
