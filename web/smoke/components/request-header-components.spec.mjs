import assert from 'node:assert/strict'
import test from 'node:test'
import { openFixture } from '../support/fixture-server.mjs'
import { visualBaseline } from '../support/visual-baseline.mjs'

const compareScreenshot = visualBaseline('request-header')

test('request header keeps its state, facts, actions, and checks aligned across container widths', async (t) => {
  const { base, browser, errors, page } = await openFixture(t, 'request-header', { page: { timezoneId: 'UTC' }, tailwind: true })
  await page.clock.setFixedTime(new Date('2026-11-06T12:00:00Z'))
  await page.goto(base, { waitUntil: 'domcontentloaded' })
  await page.evaluate(async () => {
    document.documentElement.classList.add('dark')
    await document.fonts.ready
  })
  const header = page.locator('main')
  const changes = page.getByRole('button', { name: /^Changes/ })
  await changes.waitFor()
  for (const width of [1280, 490, 486, 390, 320]) {
    await page.setViewportSize({ width, height: 700 })
    await page.evaluate(() => window.setBranch('repository-row-security'))
    await page.getByText('repository-row-security', { exact: true }).waitFor()
    await compareScreenshot(header, `header-${width}`)
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false)
  }
  await page.setViewportSize({ width: 1280, height: 700 })
  await page.evaluate(() => window.setBranch('repository-row-security-with-a-long-name-that-must-not-displace-actions'))
  await page.getByText('repository-row-security-with-a-long-name-that-must-not-displace-actions', { exact: true }).waitFor()
  await compareScreenshot(header, 'long-branch')
  for (const state of ['failed', 'merged']) {
    await page.evaluate((name) => window.setState(name), state)
    await page.getByText(state === 'failed' ? 'CI failed' : 'Merged', { exact: true }).waitFor()
    await compareScreenshot(header, state)
  }
  assert.equal(
    await page.getByRole('link', { name: 'Required PR checks', exact: true }).count(),
    0,
  )
  await page.evaluate(() => window.setState('failed'))
  assert.equal(
    await page.getByRole('link', { name: 'Required PR checks', exact: true }).getAttribute('href'),
    '/adamblumoff/scope-vcs/runs/9002#run-job-45',
  )
  await page.setViewportSize({ width: 320, height: 700 })
  await page.evaluate(() => window.setState('longFailure'))
  await page.getByRole('link', { name: /^required_web_validation_/ }).waitFor()
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false)
  await page.evaluate(() => {
    window.setState('findings')
    window.setAuthorRecord({ kind: 'history', merged: 7, closed: 2, withdrawn: 1, other_open: 3, rating: { score_sum: 18, count: 4 } })
  })
  const record = header.getByRole('button', { name: 'Rated 4.5', exact: true })
  await record.waitFor()
  assert.equal(await header.locator('[data-author-record]').count(), 1, 'the header shows one mark for the whole record')
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false)
  await page.setViewportSize({ width: 1280, height: 700 })
  await page.evaluate(() => window.setBranch('repository-row-security'))
  await page.getByText('repository-row-security', { exact: true }).waitFor()
  await compareScreenshot(header, 'author-record')
  await record.focus()
  const card = page.getByRole('tooltip')
  await card.waitFor()
  assert.equal(
    (await card.innerText()).replace(/\s+/g, ' ').trim(),
    'adamblumoff in this repository 7 merged 2 closed 1 withdrawn 3 others open 4.5 from 4 ratings',
  )
  await page.keyboard.press('Escape')
  await card.waitFor({ state: 'detached' })
  await page.evaluate(() => window.setAuthorRecord({ kind: 'history', merged: 0, closed: 4, withdrawn: 0, other_open: 0, rating: null }))
  await header.getByRole('button', { name: 'Not rated yet', exact: true }).hover()
  await card.waitFor()
  assert.equal(
    (await card.innerText()).replace(/\s+/g, ' ').trim(),
    'adamblumoff in this repository 4 closed not rated yet',
  )
  await page.evaluate(() => {
    window.setAuthorRecord(null)
    window.setBranch('repository-row-security-with-a-long-name-that-must-not-displace-actions')
  })
  await header.locator('[data-author-record]').waitFor({ state: 'detached' })
  await compareScreenshot(changes, 'changes-chevron')
  await changes.click()
  const menu = page.getByRole('dialog', { name: 'Request changes' })
  await menu.getByText('No pushes in recent activity.').waitFor()
  await compareScreenshot(menu, 'changes-menu')
  const triggerBox = await changes.boundingBox()
  const menuBox = await menu.boundingBox()
  assert(Math.abs(menuBox.y - triggerBox.y - triggerBox.height - 4) <= 1, 'Changes menu opens directly below its trigger')
  await page.keyboard.press('Escape')
  assert.equal(await menu.count(), 0)
  await page.setViewportSize({ width: 390, height: 700 })
  await changes.click()
  await menu.getByText('No pushes in recent activity.').waitFor()
  const box = await menu.boundingBox()
  assert(box.x >= 0 && box.x + box.width <= 390, 'Changes menu stays within the phone viewport')
  await page.keyboard.press('Escape')
  await page.setViewportSize({ width: 1280, height: 700 })
  await changes.hover()
  await page.getByRole('tooltip', { name: 'Changes · 203 files' }).waitFor()
  const tooltipName = 'CI runs publicly, so these changes are public.'
  await page.getByRole('button', { name: 'Public', exact: true }).hover()
  await page.getByRole('tooltip', { name: tooltipName }).waitFor()
  const moreActions = page.getByRole('button', { name: 'More request actions', exact: true })
  const closedMoreActions = await moreActions.boundingBox()
  await moreActions.click()
  assert.deepEqual(await moreActions.boundingBox(), closedMoreActions, 'Opening more actions keeps the trigger in place')
  assert.equal(
    await page.getByRole('dialog', { name: 'More request actions' }).getByRole('link', { name: 'Browse code', exact: true }).getAttribute('href'),
    '/adamblumoff/scope-vcs/code?request=request',
  )
  await page.keyboard.press('Escape')

  const historyTrigger = header.getByRole('button', { name: 'History', exact: true })
  await historyTrigger.click()
  const history = page.getByRole('dialog', { name: 'Request history' })
  const events = history.getByRole('list', { name: 'Request events, newest first' })
  await events.getByText('Auto-merge enabled', { exact: true }).waitFor()
  assert.equal(await events.evaluate((element) => element === document.activeElement), true, 'opening History focuses its events')
  const order = await events.innerText()
  assert(
    order.indexOf('Auto-merge enabled') < order.indexOf('Revision pushed') &&
      order.indexOf('Revision pushed') < order.indexOf('Submitted'),
    'history lists events newest first',
  )
  assert.equal(
    await history.getByRole('link', { name: /^Revision pushed/ }).getAttribute('href'),
    '/adamblumoff/scope-vcs/requests/request/changes?revision=event-pushed&comparison=push',
  )
  await compareScreenshot(history, 'history')
  await page.keyboard.press('Escape')
  assert.equal(await history.count(), 0)
  assert.equal(await historyTrigger.evaluate((element) => element === document.activeElement), true)
  await page.evaluate(() => window.failNextHistoryRefresh())
  await historyTrigger.click()
  const historyFailure = history.getByRole('alert')
  await historyFailure.getByText('History refresh failed.', { exact: true }).waitFor()
  await events.getByText('Auto-merge enabled', { exact: true }).waitFor()
  await historyFailure.getByRole('button', { name: 'Retry', exact: true }).click()
  await events.getByText('Discussion resolved', { exact: true }).waitFor()
  assert.equal(await historyFailure.count(), 0)
  assert.equal(await events.evaluate((element) => element === document.activeElement), true, 'Retry keeps focus in History')
  await page.keyboard.press('Escape')
  await page.setViewportSize({ width: 390, height: 700 })
  await historyTrigger.click()
  const historyBox = await history.boundingBox()
  assert(historyBox.x >= 0 && historyBox.x + historyBox.width <= 390, 'History stays within the phone viewport')
  await page.keyboard.press('Escape')
  await page.setViewportSize({ width: 1280, height: 700 })

  const phone = await browser.newPage({ hasTouch: true, viewport: { width: 320, height: 700 } })
  await phone.goto(base, { waitUntil: 'domcontentloaded' })
  await phone.getByRole('button', { name: 'Public', exact: true }).tap()
  const publicTooltip = phone.getByRole('tooltip', { name: tooltipName })
  await publicTooltip.waitFor()
  await phone.getByRole('heading', { name: 'Enforce repository access', exact: true }).tap()
  await publicTooltip.waitFor({ state: 'hidden' })
  await phone.evaluate(() => window.setAuthorRecord({ kind: 'first_request' }))
  await phone.getByRole('button', { name: 'First request in this repository' }).tap()
  const firstTooltip = phone.getByRole('tooltip', { name: 'First request in this repository' })
  await firstTooltip.waitFor()
  await phone.getByRole('heading', { name: 'Enforce repository access', exact: true }).tap()
  await firstTooltip.waitFor({ state: 'hidden' })
  assert.deepEqual(errors, [])
})

test('a request with no change names who asked, offers the work action, and copies its commands from the menu', async (t) => {
  const { base, errors, page } = await openFixture(t, 'request-header', { tailwind: true })
  await page.clock.setFixedTime(new Date('2026-11-06T12:00:00Z'))
  await page.goto(base, { waitUntil: 'domcontentloaded' })
  await page.evaluate(async () => {
    document.documentElement.classList.add('dark')
    await document.fonts.ready
    window.setState('asked')
  })
  const header = page.locator('main')
  await header.getByText('No change yet', { exact: true }).waitFor()
  assert.equal(
    await header.getByRole('link', { name: 'GitHub #142', exact: true }).getAttribute('href'),
    'https://github.com/adamblumoff/scope-vcs/issues/142',
  )
  assert.equal(await header.getByRole('button', { name: /^Changes/ }).count(), 0)
  assert.equal(await header.getByRole('region', { name: 'CI' }).count(), 0)
  await header.getByText('r-12', { exact: true }).waitFor()
  await header.getByText('tomasz-k', { exact: true }).waitFor()
  assert.equal(await header.getByText(/scope request start/).count(), 0)
  await page.evaluate(() => {
    window.copied = []
    navigator.clipboard.writeText = async (text) => { window.copied.push(text) }
  })
  const moreButton = page.getByRole('button', { name: 'More request actions', exact: true })
  const more = page.getByRole('dialog', { name: 'More request actions' })
  await moreButton.click()
  await more.getByRole('button', { name: 'Copy command to add a change', exact: true }).click()
  await moreButton.click()
  await more.getByRole('button', { name: 'Copy start command', exact: true }).click()
  assert.deepEqual(await page.evaluate(() => window.copied), [
    'scope request start login-times-out-after-30-seconds --for r-12',
    'scope request start login-times-out-after-30-seconds --resolves r-12',
  ])
  await moreButton.click()
  assert.equal(await more.getByRole('link', { name: 'Browse code', exact: true }).count(), 0)
  await more.getByRole('button', { name: 'Close request', exact: true }).click()
  const closing = page.getByRole('alertdialog', { name: 'Close this request?' })
  const confirm = closing.getByRole('button', { name: 'Close request', exact: true })
  assert.equal(await confirm.isDisabled(), true)
  await closing.getByRole('radio', { name: 'not planned', exact: true }).check()
  assert.equal(await confirm.isDisabled(), false)
  await closing.getByRole('button', { name: 'Cancel', exact: true }).click()
  for (const width of [1280, 390]) {
    await t.test(`asked-${width}`, async () => {
      await page.setViewportSize({ width, height: 700 })
      await compareScreenshot(header, `asked-${width}`)
      assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false)
    })
  }
  await t.test('working', async () => {
    await page.setViewportSize({ width: 1280, height: 700 })
    await page.evaluate(() => window.setState('working'))
    await header.getByRole('button', { name: 'Release', exact: true }).waitFor()
    await compareScreenshot(header, 'working')
  })
  await t.test('declined', async () => {
    await page.evaluate(() => window.setState('declined'))
    await header.getByText('Closed', { exact: true }).waitFor()
    await compareScreenshot(header, 'declined')
    assert.equal(await page.getByRole('button', { name: 'Reopen', exact: true }).count(), 0)
  })
  await t.test('reopenable', async () => {
    await page.evaluate(() => window.setState('reopenable'))
    const reopen = header.getByRole('button', { name: 'Reopen', exact: true })
    await reopen.waitFor()
    await compareScreenshot(header, 'reopenable')
    await reopen.click()
    assert.deepEqual(await page.evaluate(() => window.requestedActions), [{ action: 'reopen' }])
  })
  await page.evaluate(() => window.setState('duplicate'))
  await header.getByText(/, duplicate of/).waitFor()
  assert.match(
    await header.getByRole('link', { name: 'Dark mode for the billing page', exact: true }).getAttribute('href'),
    /\/requests\/req_billing$/,
  )
  await page.evaluate(() => window.setState('resolving'))
  await header.getByText(/^resolves\s*Login times out/).waitFor()
  assert.match(
    await header.getByRole('link', { name: 'Login times out after 30 seconds on slow connections', exact: true }).getAttribute('href'),
    /\/requests\/req_asked$/,
  )
  assert.deepEqual(errors, [])
})

test('a native ask names its Scope asker and shows how far the requests resolving it have landed', async (t) => {
  const { base, errors, page } = await openFixture(t, 'request-header', { tailwind: true })
  await page.clock.setFixedTime(new Date('2026-11-06T12:00:00Z'))
  await page.goto(base, { waitUntil: 'domcontentloaded' })
  await page.evaluate(async () => {
    document.documentElement.classList.add('dark')
    await document.fonts.ready
    window.setState('native')
  })
  const header = page.locator('main')
  await header.getByText('devon', { exact: true }).waitFor()
  assert.equal(await header.getByRole('link', { name: /^GitHub #/ }).count(), 0)
  const resolution = header.getByRole('region', { name: 'Resolved by' })
  await resolution.getByText('1 of 2 resolving requests merged', { exact: true }).waitFor()
  assert.match(
    await resolution.getByRole('link', { name: 'Count badge in the phone tab bar', exact: true }).getAttribute('href'),
    /\/requests\/req_badge_mobile$/,
  )
  await page.getByRole('button', { name: 'More request actions', exact: true }).click()
  assert.equal(
    await page.getByRole('dialog', { name: 'More request actions' }).getByRole('button', { name: 'Copy command to add a change', exact: true }).getAttribute('title'),
    'scope request start show-the-open-request-count --for r-3',
  )
  await page.keyboard.press('Escape')
  for (const width of [1280, 320]) {
    await page.setViewportSize({ width, height: 700 })
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false)
  }
  assert.deepEqual(errors, [])
})
