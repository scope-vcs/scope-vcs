import assert from 'node:assert/strict'
import test from 'node:test'
import { fixtureClerk, openFixture } from '../support/fixture-server.mjs'

const PNG_800x400_SVG = `<svg xmlns="http://www.w3.org/2000/svg" width="800" height="400" viewBox="0 0 800 400">
  <rect width="800" height="400" fill="#0f172a"/>
  <rect x="32" y="32" width="736" height="336" rx="12" fill="#1e293b" stroke="#38bdf8" stroke-width="4"/>
  <text x="400" y="212" fill="#e2e8f0" font-family="sans-serif" font-size="36" text-anchor="middle">Scope Request Media Preview</text>
</svg>`

test('request photo attachment reserves its frame while loading, reveals without layout shift, and recovers from errors in-place', async (t) => {
  const { base, errors, page } = await openFixture(t, 'request-attachment-media', { aliases: [fixtureClerk], tailwind: true })

  let releaseFirstImage
  const firstImagePending = new Promise((resolve) => { releaseFirstImage = resolve })
  let imageRequests = 0

  await page.route('**/api/media/adam/scope/req-42/att-photo-1/derivatives/deriv-photo-1*', async (route) => {
    imageRequests += 1
    assert.equal(new URL(route.request().url()).searchParams.get('k'), 'viewer-partition-key-01')
    if (imageRequests === 1) {
      await firstImagePending
    }
    await route.fulfill({
      body: PNG_800x400_SVG,
      contentType: 'image/svg+xml',
      headers: { 'cache-control': 'private, max-age=31536000, immutable, no-transform' },
      status: 200,
    })
  })

  await page.goto(base, { timeout: 30_000, waitUntil: 'domcontentloaded' })
  const below = page.getByTestId('below-media')
  await below.waitFor({ state: 'visible' })
  assert.deepEqual(errors, [])
  const img = page.locator('img[alt="Diff preview"]')
  await img.waitFor({ state: 'attached' })

  const boxWhileLoading = await below.boundingBox()
  assert.ok(boxWhileLoading, 'paragraph below media should be laid out during loading')
  assert.equal(await img.getAttribute('loading'), 'eager')
  assert.equal(await img.getAttribute('fetchpriority'), 'high')

  const downloadLink = page.getByRole('link', { name: 'Download original' })
  assert.equal(
    await downloadLink.getAttribute('href'),
    '/api/media/adam/scope/req-42/att-photo-1/original',
  )

  releaseFirstImage()
  await page.waitForFunction(() => {
    const el = document.querySelector('img[alt="Diff preview"]')
    return el instanceof HTMLImageElement && getComputedStyle(el).opacity === '1'
  })

  const boxAfterLoad = await below.boundingBox()
  assert.ok(boxAfterLoad)
  assert.equal(Math.round(boxAfterLoad.y), Math.round(boxWhileLoading.y), 'loading to loaded must not shift layout')

  const toggle = page.getByRole('button', { name: 'Toggle media' })
  await toggle.click()
  await img.waitFor({ state: 'detached' })
  await toggle.click()
  await img.waitFor({ state: 'visible' })
  assert.equal(await img.getAttribute('data-instant'), 'true')

  const errorPage = await page.context().browser().newPage({ viewport: { width: 1280, height: 900 } })
  t.after(() => errorPage.close())
  let errorAttempts = 0
  await errorPage.route('**/api/media/adam/scope/req-42/att-photo-1/derivatives/deriv-photo-1*', async (route) => {
    errorAttempts += 1
    if (errorAttempts === 1) {
      await route.fulfill({ body: 'error', headers: { 'cache-control': 'no-store' }, status: 502 })
      return
    }
    await route.fulfill({
      body: PNG_800x400_SVG,
      contentType: 'image/svg+xml',
      headers: { 'cache-control': 'private, max-age=31536000, immutable, no-transform' },
      status: 200,
    })
  })
  await errorPage.goto(base, { timeout: 30_000 })
  const retry = errorPage.getByRole('button', { name: 'Retry' })
  await retry.waitFor({ state: 'visible' })
  const boxOnError = await errorPage.getByTestId('below-media').boundingBox()
  assert.ok(boxOnError)
  assert.equal(Math.round(boxOnError.y), Math.round(boxWhileLoading.y), 'error overlay must keep the reserved frame height')

  await retry.click()
  await errorPage.waitForFunction(() => {
    const el = document.querySelector('img[alt="Diff preview"]')
    return el instanceof HTMLImageElement && getComputedStyle(el).opacity === '1'
  })
  assert.equal(errorAttempts, 2)
  assert.deepEqual(errors, [])
})
