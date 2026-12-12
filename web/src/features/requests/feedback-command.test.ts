import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import test from 'node:test'
import { feedbackCommand, feedbackDraft } from './feedback-command'

test('a public ask passes the chosen view and literal text as separate CLI arguments', () => {
  const question = "-- Can you try 'Quick start' with $HOME?"
  const body = "- What's unclear?\n- Include `version` and $(printf example)."
  const command = feedbackCommand('example/project', 'readers', question, body)
  const args = execFileSync('sh', {
    input: `scope() { printf '%s\\0' "$@"; }\n${command}`,
    encoding: 'utf8',
  })
  assert.deepEqual(args.split('\0'), [
    'request', 'ask', '--repo', 'example/project', '--view', 'readers', `--body=${body}`, '--', question, '',
  ])
})

test('preview counts UTF-8 bytes including the CLI argument prefix', () => {
  const body = 'x'.repeat(128 * 1024 - 8)
  assert.equal(feedbackDraft('é'.repeat(128), body).canPreview, true)
  assert.equal(feedbackDraft('é'.repeat(129), body).canPreview, false)
  assert.equal(feedbackDraft('Question', body + 'x').canPreview, false)
})
