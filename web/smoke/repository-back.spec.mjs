import assert from 'node:assert/strict'
import { test } from 'node:test'
import { baseUrl, repoPath, withPage } from './browser-smoke.mjs'

const readNonce = (page) => page.locator('script[nonce]').first().evaluate((script) => script.nonce)

const isFilledIn = (page) => page.evaluate(() => Object.keys(sessionStorage).some((key) => key.startsWith('scope-drawn-')))

const withFilledPage = (run) => withPage(repoPath, async (page) => {
  for (let attempt = 0; attempt < 5 && !await isFilledIn(page); attempt++) await page.reload()
  assert.ok(await isFilledIn(page), 'the server never filled the page in')
  await run(page)
})

async function expectFreshPage(page, previousNonce) {
  await page.waitForFunction((previous) => {
    const script = document.querySelector('script[nonce]')
    return script && script.nonce !== previous
  }, previousNonce)
  await page.getByRole('navigation', { name: 'Primary' }).waitFor()
}

const comeBack = (page, { leavesAs = 0, signedInAt, wakesAs = signedInAt }) => page.evaluate(([leaving, current, woken]) => {
  document.cookie = `__client_uat=${leaving}; path=/`
  dispatchEvent(new PageTransitionEvent('pagehide', { persisted: true }))
  document.cookie = `__client_uat=${current}; path=/`
  document.dispatchEvent(new Event('visibilitychange', { bubbles: true }))
  document.cookie = `__client_uat=${woken}; path=/`
  dispatchEvent(new PageTransitionEvent('pageshow', { persisted: true }))
  return document.documentElement.hidden
}, [leavesAs, signedInAt, wakesAs])

test('Back asks for a repository page again instead of redrawing the stored copy', async () => {
  await withFilledPage(async (page) => {
    const first = await readNonce(page)
    await page.goto(`${baseUrl}/privacy`)
    await page.goBack({ waitUntil: 'commit' })
    await expectFreshPage(page, first)
  })
})

test('a repository page the browser kept alive is dropped only when the account changed', async () => {
  await withFilledPage(async (page) => {
    const first = await readNonce(page)
    assert.equal(await comeBack(page, { signedInAt: 0 }), false)
    assert.equal(await readNonce(page), first)
    assert.equal(await comeBack(page, { signedInAt: 5 }), true)
    await expectFreshPage(page, first)
  })
})

test('a dropped page cannot put its old sign-in back', async () => {
  await withFilledPage(async (page) => {
    const first = await readNonce(page)
    assert.equal(await comeBack(page, { signedInAt: 5, wakesAs: 4 }), true)
    await expectFreshPage(page, first)
    const signIn = (await page.context().cookies()).find(({ name }) => name === '__client_uat')
    assert.equal(signIn.value, '5')
  })
})

test('a page drawn before signing in is dropped after signing out again', async () => {
  await withFilledPage(async (page) => {
    const first = await readNonce(page)
    assert.equal(await comeBack(page, { leavesAs: 5, signedInAt: 0 }), true)
    await expectFreshPage(page, first)
  })
})
