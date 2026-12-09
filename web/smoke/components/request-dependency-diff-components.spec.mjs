import assert from 'node:assert/strict'
import test from 'node:test'
import { fixtureClerk, fixturePath, openFixture } from '../support/fixture-server.mjs'

const shot = async (target, name) => {
  if (process.env.SCOPE_COMPONENT_SCREENSHOT) {
    await target.screenshot({ animations: 'disabled', path: `${process.env.SCOPE_COMPONENT_SCREENSHOT}-${name}.png` })
  }
}

test('request dependency diff aligns with checks and description across states and viewports', async (t) => {
  const { base, errors, page } = await openFixture(t, 'request-dependency-diff', {
    aliases: [
      fixtureClerk,
      { find: '@/routes/-repo-dependency-actions', replacement: fixturePath('request-dependency-diff', 'dependency-actions.ts') },
    ],
    tailwind: true,
  })
  await page.goto(base, { timeout: 30_000, waitUntil: 'domcontentloaded' })

  const deps = page.getByRole('region', { name: 'Dependency changes' })
  const toggle = deps.getByRole('button', { name: /Dependencies \+4 \/ −1 edges/ })
  await toggle.waitFor()
  assert.equal(await toggle.getAttribute('aria-expanded'), 'false')

  const alignment = await page.evaluate(() => {
    const box = (selector) => document.querySelector(selector)?.getBoundingClientRect()
    const bar = box('.request-check-bar')
    const network = box('.request-dependency-diff .request-check-toggle svg')
    const checksLabel = box('.request-checks .request-check-toggle > span:nth-child(2)')
    const depsLabel = box('.request-dependency-diff .request-check-toggle > span:nth-child(2)')
    const middle = (rect) => rect && rect.top + rect.height / 2
    return {
      barLeft: bar?.left,
      barMiddle: middle(bar),
      checksLabel: checksLabel?.left,
      checksLabelMiddle: middle(checksLabel),
      depsLabel: depsLabel?.left,
      depsLabelMiddle: middle(depsLabel),
      description: box('main > div section p')?.left,
      heading: box('h1')?.left,
      networkPaintLeft: network && network.left,
      networkMiddle: middle(network),
    }
  })
  for (const [key, value] of Object.entries(alignment)) assert.ok(typeof value === 'number', `${key} measured`)
  const near = (a, b, label, tolerance = 0.25) => assert.ok(Math.abs(alignment[a] - alignment[b]) <= tolerance, `${label}: ${a}=${alignment[a]} ${b}=${alignment[b]}`)
  near('barLeft', 'description', 'check bar left edge matches description')
  near('barLeft', 'heading', 'check bar left edge matches heading')
  near('networkPaintLeft', 'barLeft', 'painted network icon edge matches check bar edge')
  assert.equal(await deps.locator('.request-dependency-diff-slot svg').getAttribute('viewBox'), '1 0 24 24')
  near('depsLabel', 'checksLabel', 'Dependencies label starts with Checks passed')
  near('barMiddle', 'checksLabelMiddle', 'check bar centers on its label', 0.5)
  near('networkMiddle', 'depsLabelMiddle', 'network icon centers on its label', 0.5)
  assert.equal(await deps.evaluate((el) => getComputedStyle(el).paddingTop), '0px')
  await shot(page, 'collapsed')

  await toggle.click()
  assert.equal(await toggle.getAttribute('aria-expanded'), 'true')
  const emptyNote = deps.getByText("Imports changed; no files became hidden from their importers' readers.")
  await emptyNote.waitFor()
  const noteLeft = await emptyNote.evaluate((el) => el.getBoundingClientRect().left)
  assert.ok(Math.abs(noteLeft - alignment.description) <= 0.25, `expanded note (${noteLeft}) aligns with description (${alignment.description})`)
  await shot(page, 'expanded-edges')

  await page.evaluate(() => window.setMode('crossings', 'req_2'))
  const crossingToggle = deps.getByRole('button', { name: /Dependencies \+4 \/ −1 edges/ })
  await deps.getByText('1 new crossing', { exact: true }).waitFor()
  assert.equal(await crossingToggle.getAttribute('aria-expanded'), 'false')
  await crossingToggle.click()
  await deps.getByRole('list', { name: 'New crossings' }).getByText('core/secret.ts').waitFor()
  await deps.getByRole('list', { name: 'Resolved crossings' }).getByText('core/internal.ts').waitFor()
  await deps.getByRole('list', { name: 'Files with no known references after this change' }).getByText('web/src/old.ts').waitFor()
  await shot(page, 'expanded-crossings')

  for (const width of [390, 320]) {
    await page.setViewportSize({ width, height: 844 })
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true)
  }
  await shot(page, 'mobile-320')

  await page.setViewportSize({ width: 1280, height: 900 })
  await page.evaluate(() => window.setShowChecks(false))
  const divider = await deps.locator('.request-dependency-diff-line').evaluate((line) => getComputedStyle(line).borderTopWidth)
  assert.equal(divider, '1px')

  await page.evaluate(() => window.setMode('failed', 'req_3'))
  await deps.getByText('Dependency changes unavailable', { exact: true }).waitFor()
  const failedIconPaintLeft = await deps.locator('svg').first().evaluate((svg) => svg.getBoundingClientRect().left)
  assert.ok(Math.abs(failedIconPaintLeft - alignment.description) <= 0.25, `failed icon (${failedIconPaintLeft}) aligns with description (${alignment.description})`)
  const beforeRetry = await page.evaluate(() => window.dependencyDiffLoads)
  await deps.getByRole('button', { name: 'Retry', exact: true }).click()
  await page.waitForFunction((count) => window.dependencyDiffLoads > count, beforeRetry)

  assert.deepEqual(errors, [])
})
