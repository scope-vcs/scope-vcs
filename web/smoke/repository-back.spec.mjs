import assert from 'node:assert/strict'
import { test } from 'node:test'
import { baseUrl, repoPath, withPage } from './browser-smoke.mjs'
import { expectFreshPage, readNonce } from './coming-back.mjs'

const isFilledIn = (page) => page.evaluate(() => Object.keys(sessionStorage).some((key) => key.startsWith('scope-drawn-')))
const isRepositoryPage = (url) => url.pathname === repoPath
const becomeSomeoneElse = (page) => page.context().addCookies([{ name: '__client_uat', value: '5', url: baseUrl }])

const withFilledPage = (run) => withPage(repoPath, async (page) => {
  for (let attempt = 0; attempt < 5 && !await isFilledIn(page); attempt++) await page.reload()
  assert.ok(await isFilledIn(page), 'the server never filled the page in')
  await run(page, await readNonce(page))
})

async function fetchFilledPage(page) {
  for (let attempt = 0; attempt < 5; attempt++) {
    const stored = await page.request.fetch(`${baseUrl}${repoPath}`)
    const html = await stored.text()
    if (html.includes('scopeDrawnFor(')) return { stored, html }
  }
  return assert.fail('the server never filled the page in')
}

const leave = (page) => page.goto(`${baseUrl}/privacy`)

test('Back asks for a repository page again instead of redrawing the stored copy', async () => {
  await withFilledPage(async (page, nonce) => {
    await leave(page)
    await page.goBack({ waitUntil: 'commit' })
    await expectFreshPage(page, nonce)
  })
})

test('Back does not redraw another person’s stored page when the browser lost its record of it', async () => {
  await withFilledPage(async (page, nonce) => {
    await leave(page)
    await becomeSomeoneElse(page)
    await page.evaluate(() => sessionStorage.clear())
    await page.goBack({ waitUntil: 'commit' })
    await expectFreshPage(page, nonce)
  })
})

test('a browser that only has the stored page asks once, then shows it or offers a button', async () => {
  for (const someoneElse of [false, true]) {
    await withFilledPage(async (page, nonce) => {
      const { stored, html } = await fetchFilledPage(page)
      const storedNonce = html.match(/nonce="([^"]+)"/)[1]
      assert.notEqual(storedNonce, nonce)
      let asked = 0
      await page.route(isRepositoryPage, async (route) => {
        asked++
        await route.fulfill({ status: 200, headers: stored.headers(), body: html })
      })
      await page.goto(`${baseUrl}${repoPath}`)
      await leave(page)
      if (someoneElse) await becomeSomeoneElse(page)
      asked = 0
      await page.goBack({ waitUntil: 'commit' })
      const repository = page.getByRole('navigation', { name: 'Primary' })
      await (someoneElse ? page.getByRole('button', { name: 'Reload', exact: true }) : repository).waitFor()
      await page.waitForFunction(() => document.readyState === 'complete')
      assert.equal(await repository.count(), someoneElse ? 0 : 1)
      assert.equal(asked, 2)
    })
  }
})

test('a newer stored page of someone else is not trusted after an unfinished reload', async () => {
  await withFilledPage(async (page) => {
    const { stored, html } = await fetchFilledPage(page)
    const storedNonce = html.match(/nonce="([^"]+)"/)[1]
    const copy = (nonce, person) => ({
      status: 200,
      headers: { ...stored.headers(), 'content-security-policy': stored.headers()['content-security-policy'].replace(storedNonce, nonce) },
      body: html.replaceAll(storedNonce, nonce).replace(/scopeDrawnFor\("[^"]*"\)/, `scopeDrawnFor("${person}")`),
    })
    const reloadStarted = Promise.withResolvers()
    const answers = [
      (route) => route.fulfill(copy('older', '5')),
      () => reloadStarted.resolve(),
      (route) => route.fulfill(copy('newer', '5')),
      (route) => route.fulfill(copy('fresh', '')),
    ]
    await page.route(isRepositoryPage, (route) => answers.shift()(route))
    await page.goto(`${baseUrl}${repoPath}`, { waitUntil: 'commit' })
    await reloadStarted.promise
    await leave(page)
    await page.goBack({ waitUntil: 'commit' })
    await page.waitForFunction(() => document.querySelector('script[nonce]')?.nonce === 'fresh')
    await page.getByRole('navigation', { name: 'Primary' }).waitFor()
    assert.equal(answers.length, 0)
  })
})
