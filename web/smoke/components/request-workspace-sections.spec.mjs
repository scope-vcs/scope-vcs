import assert from 'node:assert/strict'
import test from 'node:test'
import { fixtureClerk, fixtureRepositorySearch, openFixture } from '../support/fixture-server.mjs'

function row(id, group, nextStep, status) {
  return {
    request: {
      id,
      title: `Request ${id}`,
      stack_parent: null,
      stack_depth: 1,
      mergeability: { status, current_main_oid: null, request_head_oid: 'head', reason: null },
      diff_stat: { additions: 12, deletions: 3, changed_files: 2 },
    },
    author: { handle: 'adam' },
    attention: { group, stack_group: group, reason: 'authored', can_set_aside: true },
    attention_at_unix: 1_790_000_000,
    next_step: nextStep,
  }
}

test('sidebar sections keep open requests in their group and align labels with the topbar logo', async (t) => {
  const { base, errors, page } = await openFixture(t, 'request-workspace', { aliases: [fixtureClerk, fixtureRepositorySearch], tailwind: true })
  await page.setViewportSize({ width: 1280, height: 1000 })
  await page.goto(new URL('/adam/demo/requests/selected', base).href)
  await page.locator('[data-request-id]').first().waitFor()
  const queuePage = (requests) => ({ requests, next_cursor: null, next_attention_at_unix: null })
  await page.evaluate((pages) => window.setQueue({ pages, maintainer: true, loading: false }), {
    active: queuePage([row('ready', 'needs_you', 'merge', 'Ready')]),
    unclaimed: queuePage([]),
    set_aside: queuePage([row('snoozed', 'set_aside', 'merge', 'Ready')]),
    done: queuePage([row('merged', 'done', 'done', 'Merged')]),
  })
  const sidebar = page.locator('.request-workspace-sidebar')
  const needsYou = () => sidebar.locator('.request-workspace-needs-you [data-request-id]').evaluateAll((rows) => rows.map((row) => row.dataset.requestId))
  const group = (id) => sidebar.locator(`[data-request-id="${id}"]`).evaluate((row) => row.closest('.request-workspace-disclosures, .request-workspace-current, .request-workspace-needs-you').className)
  for (const [label, id] of [['Set aside', 'snoozed'], ['Done', 'merged']]) {
    await sidebar.getByRole('button', { name: new RegExp(label) }).click()
    const link = sidebar.locator(`[data-request-id="${id}"] .request-workspace-row-link`)
    const before = await link.boundingBox()
    await link.click()
    await page.waitForURL(new RegExp(`/${id}$`))
    assert.equal(await link.getAttribute('aria-current'), 'page')
    assert.deepEqual(await needsYou(), ['ready'], `opening ${id} keeps it out of Needs you`)
    assert.equal(await group(id), 'request-workspace-disclosures', `${id} stays in ${label}`)
    assert.deepEqual(await link.boundingBox(), before, `${id} stays where it was clicked`)
  }
  await page.keyboard.press('[')
  await page.locator('.request-workspace-sidebar[data-state="closed"]:not([data-closing])').waitFor()
  assert.equal(await group('merged'), 'request-workspace-current', 'the collapsed rail still shows the open request')
  await page.keyboard.press('[')
  await page.locator('.request-workspace-sidebar[data-state="pinned"]').waitFor()
  await page.evaluate((pages) => window.setQueue({ pages, maintainer: true, loading: false }), {
    active: queuePage([row('waiting', 'waiting', 'wait', 'ReviewsPending')]),
    unclaimed: queuePage([]),
    set_aside: queuePage([]),
    done: queuePage([row('merged', 'done', 'done', 'Merged')]),
  })
  await sidebar.getByText('You’re caught up.').waitFor()
  await page.evaluate(() => Promise.all(document.getAnimations()
    .filter((animation) => animation instanceof CSSTransition)
    .map((animation) => animation.finished.catch(() => {}))))
  for (const viewport of [{ width: 1280, height: 900 }, { width: 390, height: 844 }]) {
    await page.setViewportSize(viewport)
    if (viewport.width <= 700) {
      await page.getByRole('navigation', { name: 'Primary' }).getByRole('link', { name: 'Requests', exact: true }).click()
      await sidebar.waitFor()
    }
    const layout = await page.evaluate(() => {
      const logo = document.querySelector('a[aria-label="Scope home"] img').getBoundingClientRect()
      const sidebar = document.querySelector('.request-workspace-sidebar').getBoundingClientRect()
      const caughtUp = document.querySelector('.request-workspace-needs-you .request-workspace-rows > p')
      const range = document.createRange()
      range.selectNodeContents(caughtUp.firstChild)
      const disclosure = (name) => {
        const button = [...document.querySelectorAll('.request-workspace-group-toggle')]
          .find((node) => node.textContent.includes(name))
        const chevron = button.querySelector('svg').getBoundingClientRect()
        const label = button.querySelector('span').getBoundingClientRect()
        return { chevron: chevron.toJSON(), label: label.toJSON() }
      }
      return {
        logoMarkLeft: logo.left + (logo.width * 2.5) / 24,
        sidebarLeft: sidebar.left,
        needsYouLeft: document.querySelector('.request-workspace-needs-you > h2 > span:first-child').getBoundingClientRect().left,
        caughtUpLeft: range.getBoundingClientRect().left,
        waiting: disclosure('Waiting on others'),
        done: disclosure('Done'),
      }
    })
    for (const [name, left] of [
      ['Needs you', layout.needsYouLeft],
      ['You’re caught up.', layout.caughtUpLeft],
      ['Waiting on others', layout.waiting.label.left],
      ['Done', layout.done.label.left],
    ]) {
      assert(Math.abs(left - layout.logoMarkLeft) <= 1, `${name} (${left}) aligns with topbar logo (${layout.logoMarkLeft}) at ${viewport.width}px`)
    }
    for (const [name, { chevron, label }] of [['Waiting on others', layout.waiting], ['Done', layout.done]]) {
      assert(chevron.left >= layout.sidebarLeft, `${name} chevron stays inside sidebar at ${viewport.width}px`)
      assert(chevron.right < label.left, `${name} chevron hangs left of its label at ${viewport.width}px`)
      assert(Math.abs(chevron.top + chevron.height / 2 - (label.top + label.height / 2)) <= 1, `${name} chevron centers on its label at ${viewport.width}px`)
    }
    if (process.env.SCOPE_COMPONENT_SCREENSHOT) {
      await page.screenshot({ path: `${process.env.SCOPE_COMPONENT_SCREENSHOT}.alignment-${viewport.width}.png` })
    }
    if (viewport.width === 1280) {
      await sidebar.getByRole('button', { name: /Waiting on others/ }).click()
      const waitingMarkLeft = await sidebar.locator('[data-request-id="waiting"] .request-workspace-row-mark')
        .evaluate((node) => node.getBoundingClientRect().left)
      assert(Math.abs(waitingMarkLeft - layout.logoMarkLeft) <= 1, `expanded row mark (${waitingMarkLeft}) aligns with topbar logo (${layout.logoMarkLeft})`)
      if (process.env.SCOPE_COMPONENT_SCREENSHOT) {
        await page.screenshot({ path: `${process.env.SCOPE_COMPONENT_SCREENSHOT}.alignment-expanded.png` })
      }
    }
  }
  assert.deepEqual(errors, [])
})
