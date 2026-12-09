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
    const track = document.querySelector('.request-check-track')?.getBoundingClientRect()
    const bar = document.querySelector('.request-check-bar')?.getBoundingClientRect()
    const checksLabel = document.querySelector('.request-checks .request-check-toggle > span:nth-child(2)')?.getBoundingClientRect().left
    const network = document.querySelector('.request-dependency-diff .request-check-toggle svg')?.getBoundingClientRect()
    const depsLabel = document.querySelector('.request-dependency-diff .request-check-toggle > span:nth-child(2)')?.getBoundingClientRect().left
    const description = document.querySelector('main > div section p')?.getBoundingClientRect().left
    return {
      barCenter: bar && bar.left + bar.width / 2,
      checksLabel,
      depsLabel,
      description,
      networkCenter: network && network.left + network.width / 2,
      networkLeft: network?.left,
      trackLeft: track?.left,
    }
  })
  assert.ok(alignment.trackLeft !== undefined && alignment.networkLeft !== undefined && alignment.description !== undefined)
  assert.ok(alignment.barCenter !== undefined && alignment.networkCenter !== undefined)
  assert.ok(alignment.checksLabel !== undefined && alignment.depsLabel !== undefined)
  assert.ok(Math.abs(alignment.networkLeft - alignment.trackLeft) <= 1, `network (${alignment.networkLeft}) aligns with check track (${alignment.trackLeft})`)
  assert.ok(Math.abs(alignment.networkLeft - alignment.description) <= 1, `network (${alignment.networkLeft}) aligns with description (${alignment.description})`)
  assert.ok(Math.abs(alignment.barCenter - alignment.networkCenter) <= 1, `check bar center (${alignment.barCenter}) aligns with network center (${alignment.networkCenter})`)
  assert.ok(Math.abs(alignment.depsLabel - alignment.checksLabel) <= 1, `Dependencies (${alignment.depsLabel}) aligns with Checks passed (${alignment.checksLabel})`)
  assert.equal(await deps.evaluate((el) => getComputedStyle(el).paddingTop), '0px')
  await shot(page, 'collapsed')

  await toggle.click()
  assert.equal(await toggle.getAttribute('aria-expanded'), 'true')
  const emptyNote = deps.getByText("Imports changed; no files became hidden from their importers' readers.")
  await emptyNote.waitFor()
  const noteLeft = await emptyNote.evaluate((el) => el.getBoundingClientRect().left)
  assert.ok(Math.abs(noteLeft - alignment.description) <= 1, `expanded note (${noteLeft}) aligns with description (${alignment.description})`)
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
  const failedIconLeft = await deps.locator('svg').first().evaluate((svg) => svg.getBoundingClientRect().left)
  assert.ok(Math.abs(failedIconLeft - alignment.description) <= 1)
  const beforeRetry = await page.evaluate(() => window.dependencyDiffLoads)
  await deps.getByRole('button', { name: 'Retry', exact: true }).click()
  await page.waitForFunction((count) => window.dependencyDiffLoads > count, beforeRetry)

  assert.deepEqual(errors, [])
})
