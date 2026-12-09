import assert from 'node:assert/strict'
import test from 'node:test'
import { fixtureClerk, fixturePath, openFixture } from '../support/fixture-server.mjs'

const shot = async (target, name) => {
  if (process.env.SCOPE_COMPONENT_SCREENSHOT) {
    await target.screenshot({ animations: 'disabled', path: `${process.env.SCOPE_COMPONENT_SCREENSHOT}-${name}.png` })
  }
}

test('request dependency diff shares the checks line and aligns across states and viewports', async (t) => {
  const { base, errors, page } = await openFixture(t, 'request-dependency-diff', {
    aliases: [
      fixtureClerk,
      { find: '@/routes/-repo-dependency-actions', replacement: fixturePath('request-dependency-diff', 'dependency-actions.ts') },
    ],
    tailwind: true,
  })
  await page.goto(base, { timeout: 30_000, waitUntil: 'domcontentloaded' })

  const strip = page.getByRole('region', { name: 'CI' })
  const toggle = strip.getByRole('button', { name: /Dependencies \+4 \/ −1 edges/ })
  await toggle.waitFor()
  assert.equal(await toggle.getAttribute('aria-expanded'), 'false')

  const alignment = await page.evaluate(() => {
    const box = (selector) => document.querySelector(selector)?.getBoundingClientRect()
    const middle = (rect) => rect && (rect.top + rect.bottom) / 2
    const buttons = [...document.querySelectorAll('.request-checks-line .request-check-toggle')]
    const [checksButton, botsButton, depsButton] = buttons.map((button) => button.getBoundingClientRect())
    const bar = box('.request-check-bar')
    const network = buttons[2]?.querySelector('svg')?.getBoundingClientRect()
    return {
      barLeft: bar?.left,
      botsMiddle: middle(botsButton),
      checksMiddle: middle(checksButton),
      depsMiddle: middle(depsButton),
      description: box('main > div section p')?.left,
      heading: box('h1')?.left,
      networkMiddle: middle(network),
    }
  })
  for (const [key, value] of Object.entries(alignment)) assert.ok(typeof value === 'number', `${key} measured`)
  const near = (a, b, label, tolerance = 0.25) => assert.ok(Math.abs(alignment[a] - alignment[b]) <= tolerance, `${label}: ${a}=${alignment[a]} ${b}=${alignment[b]}`)
  near('barLeft', 'description', 'check bar left edge matches description')
  near('barLeft', 'heading', 'check bar left edge matches heading')
  near('depsMiddle', 'checksMiddle', 'Dependencies shares the CI checks line', 1)
  near('botsMiddle', 'checksMiddle', 'Review bots share the CI checks line', 1)
  near('networkMiddle', 'depsMiddle', 'network icon centers on its toggle', 0.5)
  assert.equal(await toggle.locator('svg').first().getAttribute('viewBox'), '1 0 24 24')
  await shot(page, 'collapsed')

  await toggle.click()
  assert.equal(await toggle.getAttribute('aria-expanded'), 'true')
  const panel = page.getByRole('region', { name: 'Dependency changes' })
  const emptyNote = panel.getByText("Imports changed; no files became hidden from their importers' readers.")
  await emptyNote.waitFor()
  const noteLeft = await emptyNote.evaluate((el) => el.getBoundingClientRect().left)
  assert.ok(Math.abs(noteLeft - alignment.description) <= 0.25, `expanded note (${noteLeft}) aligns with description (${alignment.description})`)
  await shot(page, 'expanded-edges')

  await page.evaluate(() => window.setMode('crossings', 'req_2'))
  const crossingToggle = strip.getByRole('button', { name: /Dependencies \+4 \/ −1 edges/ })
  await strip.getByText('1 new crossing', { exact: true }).waitFor()
  assert.equal(await crossingToggle.getAttribute('aria-expanded'), 'false')
  await crossingToggle.click()
  await panel.getByRole('list', { name: 'New crossings' }).getByText('core/secret.ts').waitFor()
  await panel.getByRole('list', { name: 'Resolved crossings' }).getByText('core/internal.ts').waitFor()
  await panel.getByRole('list', { name: 'Files with no known references after this change' }).getByText('web/src/old.ts').waitFor()
  await shot(page, 'expanded-crossings')

  for (const width of [390, 320]) {
    await page.setViewportSize({ width, height: 844 })
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true)
  }
  const wrappedEdges = await page.evaluate(() => ({
    barLeft: document.querySelector('.request-check-bar')?.getBoundingClientRect().left,
    description: document.querySelector('main > div section p')?.getBoundingClientRect().left,
    networkLeft: document.querySelectorAll('.request-checks-line .request-check-toggle')[2]?.querySelector('svg')?.getBoundingClientRect().left,
  }))
  assert.ok(Math.abs(wrappedEdges.networkLeft - wrappedEdges.barLeft) <= 0.25)
  assert.ok(Math.abs(wrappedEdges.networkLeft - wrappedEdges.description) <= 0.25)
  await shot(page, 'mobile-320')

  await page.setViewportSize({ width: 1280, height: 900 })
  await page.evaluate(() => window.setShowChecks(false))
  const depsOnly = page.getByRole('region', { name: 'Dependency changes' }).first()
  const divider = await depsOnly.locator('.request-checks-line').evaluate((line) => getComputedStyle(line).borderTopWidth)
  assert.equal(divider, '1px')
  const depsOnlyLeft = await depsOnly.locator('.request-check-toggle svg').first().evaluate((svg) => svg.getBoundingClientRect().left)
  assert.ok(Math.abs(depsOnlyLeft - alignment.description) <= 0.25)
  await shot(page, 'deps-only')

  await page.evaluate(() => window.setMode('failed', 'req_3'))
  await depsOnly.getByText('Dependency changes unavailable', { exact: true }).waitFor()
  const failedIconLeft = await depsOnly.locator('svg').first().evaluate((svg) => svg.getBoundingClientRect().left)
  assert.ok(Math.abs(failedIconLeft - alignment.description) <= 0.25)
  const beforeRetry = await page.evaluate(() => window.dependencyDiffLoads)
  await depsOnly.getByRole('button', { name: 'Retry', exact: true }).click()
  await page.waitForFunction((count) => window.dependencyDiffLoads > count, beforeRetry)

  assert.deepEqual(errors, [])
})
