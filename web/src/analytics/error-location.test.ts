import assert from 'node:assert/strict'
import test from 'node:test'
import { frontendErrorFrames, frontendErrorName } from './error-location'

const origin = 'https://scopevcs.com'

test('frontend error frames keep only same-origin bundle locations', () => {
  const chromium = Object.assign(new TypeError('private user text'), {
    stack: [
      'TypeError: private user text at /adam/secret',
      '    at render (https://scopevcs.com/assets/index-AbC123.js:1:2345)',
      '    at chrome-extension://abc/assets/content.js:9:9',
      '    at https://evil.test/assets/index-AbC123.js:1:1',
      '    at https://scopevcs.com/adam/secret/assets/leak.js:2:2',
    ].join('\n'),
  })
  const firefox = Object.assign(new Error('private'), {
    stack: 'load@https://scopevcs.com/assets/vendor-9z.js:3:44\n@https://scopevcs.com/assets/index-AbC123.js:1:9\n',
  })

  assert.equal(frontendErrorFrames(chromium, origin), 'index-AbC123.js:1:2345')
  assert.equal(frontendErrorFrames(firefox, origin), 'vendor-9z.js:3:44 index-AbC123.js:1:9')
  assert.equal(frontendErrorFrames('raw rejection value', origin), null)
})

test('frontend error names keep only code-defined names', () => {
  assert.equal(frontendErrorName(Object.assign(new Error('private'), { name: 'StaleBuildError' })), 'StaleBuildError')
  assert.equal(frontendErrorName(new DOMException('private', 'QuotaExceededError')), 'QuotaExceededError')
  assert.equal(frontendErrorName(new TypeError('private')), null)
  assert.equal(frontendErrorName(Object.assign(new Error('private'), { name: 'acme private-repo' })), null)
})
