import assert from 'node:assert/strict'
import { test } from 'node:test'
import { repoPath, withPage } from './browser-smoke.mjs'
import { comeBack, expectFreshPage, readNonce } from './coming-back.mjs'

const withRepositoryOpenedInTheApp = (run) => withPage('/privacy', async (page) => {
  const nonce = await readNonce(page)
  await page.waitForFunction(() => globalThis.__TSR_ROUTER__?.state.resolvedLocation)
  await page.evaluate((href) => globalThis.__TSR_ROUTER__.navigate({ href }), repoPath)
  await page.getByRole('navigation', { name: 'Primary' }).waitFor()
  await run(page, nonce)
})

test('a kept page comes back untouched for the same person and is dropped for anyone else', async () => {
  await withRepositoryOpenedInTheApp(async (page, nonce) => {
    assert.equal(await comeBack(page, { signedInAt: 0 }), false)
    assert.equal(await readNonce(page), nonce)
    assert.equal(await comeBack(page, { signedInAt: 5 }), true)
    await expectFreshPage(page, nonce)
  })
})

test('a dropped page cannot put its old sign-in back', async () => {
  await withRepositoryOpenedInTheApp(async (page, nonce) => {
    assert.equal(await comeBack(page, { signedInAt: 5, wakesAs: 4 }), true)
    await expectFreshPage(page, nonce)
    const signIn = (await page.context().cookies()).find(({ name }) => name === '__client_uat')
    assert.equal(signIn.value, '5')
  })
})

test('a page opened before signing in is dropped after signing out again', async () => {
  await withRepositoryOpenedInTheApp(async (page, nonce) => {
    assert.equal(await comeBack(page, { leavesAs: 5, signedInAt: 0 }), true)
    await expectFreshPage(page, nonce)
  })
})

test('a page is dropped when the account changed before the browser reported leaving it', async () => {
  await withRepositoryOpenedInTheApp(async (page, nonce) => {
    assert.equal(await comeBack(page, { leavesAs: 5, signedInAt: 5 }), true)
    await expectFreshPage(page, nonce)
  })
})

test('signing in inside a page keeps that page for the person who signed in', async () => {
  await withRepositoryOpenedInTheApp(async (page, nonce) => {
    await page.evaluate(() => {
      document.cookie = '__client_uat=5; path=/'
      dispatchEvent(new Event('scope-viewer-changed'))
    })
    assert.equal(await comeBack(page, { leavesAs: 5, signedInAt: 5 }), false)
    assert.equal(await readNonce(page), nonce)
  })
})

test('a dropped page that cannot reload offers a button and keeps its old content hidden', async () => {
  await withRepositoryOpenedInTheApp(async (page) => {
    await page.route((url) => url.pathname === repoPath, () => {})
    await page.evaluate(() => {
      const visible = (selector) => [...document.querySelectorAll(selector)].filter((element) => element.checkVisibility()).map((element) => element.textContent)
      setInterval(() => {
        if (document.body.hidden && visible('button').length > 0) fetch(`/shown?buttons=${visible('button')}&pages=${visible('header').length}`)
      }, 250)
    })
    const shown = page.waitForRequest((request) => request.url().includes('/shown?'))
    assert.equal(await comeBack(page, { signedInAt: 5 }), true)
    assert.equal(new URL((await shown).url()).search, '?buttons=Reload&pages=0')
  })
})
