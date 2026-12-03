import assert from 'node:assert/strict'
import test from 'node:test'
import { fixtureClerk, fixturePath, openFixture } from '../support/fixture-server.mjs'

test('a collapsed dependencies drawer loads nothing until it is opened', async (t) => {
  const { base, errors, page } = await openFixture(t, 'repository-file-dependencies', {
    aliases: [
      fixtureClerk,
      { find: '@tanstack/react-router', replacement: fixturePath('repository-file-dependencies', 'router.ts') },
      { find: '@/routes/-repo-dependency-actions', replacement: fixturePath('repository-file-dependencies', 'dependency-actions.ts') },
    ],
    tailwind: true,
  })
  await page.goto(base, { timeout: 30_000 })
  const toggle = page.getByRole('button', { name: 'Dependencies' })
  await toggle.waitFor()
  assert.equal(await toggle.getAttribute('aria-expanded'), 'false')
  await page.waitForTimeout(200)
  assert.deepEqual(await page.evaluate(() => window.dependencyLoads), [])
  assert.equal(await page.getByRole('region', { name: 'Dependencies of src/app.ts' }).count(), 0)

  await toggle.click()
  const drawer = page.getByRole('region', { name: 'Dependencies of src/app.ts' })
  await drawer.getByRole('list', { name: 'Imports' }).getByText('src/helper.ts').waitFor()
  await drawer.getByRole('list', { name: 'Imported by' }).getByText('src/main.ts').waitFor()
  assert.deepEqual(await page.evaluate(() => window.dependencyLoads), ['view:public:src/app.ts'])
  assert.equal(await toggle.getAttribute('aria-expanded'), 'true')

  await toggle.click()
  await drawer.waitFor({ state: 'detached' })
  await toggle.click()
  await drawer.getByRole('list', { name: 'Imports' }).waitFor()
  assert.deepEqual(await page.evaluate(() => window.dependencyLoads), ['view:public:src/app.ts'])
  assert.deepEqual(errors, [])
})
