import assert from 'node:assert/strict'
import test from 'node:test'
import {
  pasteReviewBotInput,
  reviewBotLogins,
  reviewBotsProblem,
  reviewBotsWithAdded,
  reviewRequestCommentDraft,
  withoutReviewBot,
  withReviewBotRequired,
} from './repo-review-bots-model'

const greptile = { login: 'greptile-apps[bot]', required: true }
const codex = { login: 'chatgpt-codex-connector[bot]', required: false }

test('review bot logins are separated by commas, spaces, or lines', () => {
  assert.deepEqual(
    reviewBotLogins(' greptile-apps[bot],chatgpt-codex-connector[bot]\n octo-reviewer[bot] ,, '),
    ['greptile-apps[bot]', 'chatgpt-codex-connector[bot]', 'octo-reviewer[bot]'],
  )
  assert.deepEqual(reviewBotLogins('  '), [])
  assert.equal(
    pasteReviewBotInput('a[bot] ', 7, 7, 'greptile-apps[bot]\r\nchatgpt-codex-connector[bot]'),
    'a[bot] greptile-apps[bot] chatgpt-codex-connector[bot]',
  )
})

test('the field names the entry the server would refuse', () => {
  assert.equal(reviewBotsProblem(['greptile-apps[bot]', 'chatgpt-codex-connector[bot]']), null)
  assert.equal(reviewBotsProblem([]), null)
  assert.equal(
    reviewBotsProblem(['greptile-apps[bot]', 'octocat']),
    '"octocat" is not a bot. Review bots are GitHub bot logins ending in [bot], like greptile-apps[bot]; people who can write to the repository are imported without being listed.',
  )
  for (const login of ['[bot]', '-octo[bot]', 'octo-[bot]', 'octo/cat[bot]', `${'a'.repeat(40)}[bot]`]) {
    assert.equal(
      reviewBotsProblem([login]),
      `"${login}" is not a GitHub bot login. Use a name like greptile-apps[bot].`,
      login,
    )
  }
  assert.equal(
    reviewBotsProblem(['greptile-apps[bot]', 'Greptile-Apps[bot]']),
    'Greptile-Apps[bot] is listed twice.',
  )
  assert.equal(
    reviewBotsProblem(Array.from({ length: 21 }, (_, index) => `bot-${index}[bot]`)),
    'A repository can list at most 20 review bots.',
  )
})

test('adding bots appends them unrequired after the listed ones, or names the first one the server would refuse', () => {
  assert.deepEqual(reviewBotsWithAdded([greptile], ' chatgpt-codex-connector[bot],\nocto-reviewer[bot] '), {
    bots: [greptile, codex, { login: 'octo-reviewer[bot]', required: false }],
    problem: null,
  })
  assert.deepEqual(reviewBotsWithAdded([greptile], ' , , '), { bots: null, problem: null })
  assert.deepEqual(reviewBotsWithAdded([greptile], 'Greptile-Apps[bot]'), {
    bots: null,
    problem: 'Greptile-Apps[bot] is listed twice.',
  })
  assert.equal(reviewBotsWithAdded([greptile], 'octocat').problem?.startsWith('"octocat" is not a bot.'), true)
  const full = Array.from({ length: 20 }, (_, index) => ({ login: `bot-${index}[bot]`, required: false }))
  assert.equal(reviewBotsWithAdded(full, 'one-more[bot]').problem, 'A repository can list at most 20 review bots.')
})

test('requiring or removing a bot changes only that bot and keeps the listed order', () => {
  assert.deepEqual(withReviewBotRequired([greptile, codex], codex.login, true), [
    greptile,
    { ...codex, required: true },
  ])
  assert.deepEqual(withReviewBotRequired([greptile, codex], greptile.login, false), [
    { ...greptile, required: false },
    codex,
  ])
  assert.deepEqual(withoutReviewBot([greptile, codex], greptile.login), [codex])
})

test('a review request comment saves when its trimmed text changes and fits 500 characters', () => {
  assert.deepEqual(reviewRequestCommentDraft('  @bot review ', '@bot review'), { tooLong: false, changed: false })
  assert.deepEqual(reviewRequestCommentDraft('', '@bot review'), { tooLong: false, changed: true })
  assert.deepEqual(reviewRequestCommentDraft('', null), { tooLong: false, changed: false })
  assert.deepEqual(reviewRequestCommentDraft('é'.repeat(500), null), { tooLong: false, changed: true })
  assert.deepEqual(reviewRequestCommentDraft('é'.repeat(501), null), { tooLong: true, changed: true })
})
