import assert from 'node:assert/strict'
import test from 'node:test'
import { Worker } from 'node:worker_threads'
import { openFixture } from '../support/fixture-server.mjs'

async function renderSource() {
  const worker = new Worker(new URL('../../src/features/code-render/code-render-worker.ts', import.meta.url))
  try {
    return await new Promise((resolve, reject) => {
      worker.on('error', reject)
      worker.on('message', (message) => {
        if (message.kind === 'ready') {
          worker.postMessage({ budget: { maxOutputBytes: 262_144 }, kind: 'file', path: 'README.html', text: '<h1>Test preview</h1>' })
        } else if (message.kind === 'html') resolve(message.html)
        else reject(new Error(`source rendered as ${message.kind}`))
      })
    })
  } finally {
    await worker.terminate()
  }
}

test('repository components retain drafts, previews and pending actions across refreshes and interaction', async (t) => {
  const sourceHtml = await renderSource()
  const { base, errors, page } = await openFixture(t, 'repository-settings', { page: { hasTouch: true }, tailwind: true })
  await page.addInitScript((value) => { window.sourceHtml = value }, sourceHtml)
  await page.goto(base, { timeout: 30_000, waitUntil: 'domcontentloaded' })
  assert.equal(await page.getByLabel('Snapshot value').textContent(), 'Retained snapshot')
  await page.getByRole('button', { name: 'Invalidate snapshot', exact: true }).click()
  assert.equal(await page.getByLabel('Snapshot loads').textContent(), '1')
  await page.getByRole('button', { name: 'Invalidate snapshot', exact: true }).click()
  await page.getByRole('button', { name: 'Invalidate snapshot', exact: true }).click()
  assert.equal(await page.getByLabel('Snapshot loads').textContent(), '1')
  assert.equal(await page.getByLabel('Snapshot value').textContent(), 'Retained snapshot')
  await page.getByRole('button', { name: 'Finish snapshot', exact: true }).click()
  await page.getByLabel('Snapshot loads').filter({ hasText: '2' }).waitFor({ timeout: 2000 })
  await page.getByRole('button', { name: 'Finish snapshot', exact: true }).click()
  await page.getByLabel('Snapshot refreshing').filter({ hasText: 'false' }).waitFor()
  assert.equal(await page.getByLabel('Snapshot value').textContent(), 'Updated snapshot')
  const initialClose = page.getByTitle('Close Two.html', { exact: true })
  assert.equal(await page.evaluate(() => matchMedia('(any-pointer: coarse)').matches), true)
  assert.equal(await initialClose.evaluate(node => getComputedStyle(node).opacity), '1')
  assert.equal(await initialClose.evaluate(node => getComputedStyle(node).minWidth), '44px')
  assert.equal(await initialClose.evaluate(node => getComputedStyle(node).minHeight), '44px')
  await page.getByLabel('Description', { exact: true }).fill('Unsaved draft')
  await page.getByRole('button', { name: 'Remote metadata update' }).click()
  assert.equal(await page.getByLabel('Description', { exact: true }).inputValue(), 'Unsaved draft')
  await page.getByText('Repository details changed while you were editing.', { exact: false }).waitFor()
  await page.getByRole('button', { name: 'Use updated details' }).click()
  assert.equal(await page.getByLabel('Description', { exact: true }).inputValue(), 'Changed elsewhere')

  const clone = page.getByRole('button', { name: 'Clone', exact: true })
  await clone.click()
  await page.getByRole('dialog').waitFor()
  await page.keyboard.press('Escape')
  assert.equal(await page.getByRole('dialog').count(), 0)
  assert.equal(await clone.evaluate(node => node === document.activeElement), true)
  await clone.click()
  await page.getByRole('button', { name: 'After clone' }).focus()
  assert.equal(await page.getByRole('dialog').count(), 0)

  await page.getByRole('button', { name: 'Delete repository', exact: true }).click()
  await page.getByRole('button', { name: 'Continue', exact: true }).click()
  await page.getByRole('alertdialog').getByRole('textbox').fill('demo')
  await page.getByRole('button', { name: 'Delete', exact: true }).click()
  await page.getByRole('alertdialog').getByRole('alert').filter({ hasText: 'Deletion denied by fixture' }).waitFor()
  await page.setViewportSize({ width: 390, height: 844 })
  const dialogBounds = await page.getByRole('alertdialog').boundingBox()
  assert(dialogBounds.x >= 0 && dialogBounds.x + dialogBounds.width <= 390)
  if (process.env.SCOPE_COMPONENT_SCREENSHOT) await page.screenshot({ path: `${process.env.SCOPE_COMPONENT_SCREENSHOT}.dialog.png` })
  await page.setViewportSize({ width: 1280, height: 900 })
  await page.keyboard.press('Escape')

  const ci = page.locator('section#ci')
  const card = ci.locator(':scope > div').nth(1)
  const rows = card.locator(':scope > div > div > div.grid')
  const row = (label) => rows.filter({ hasText: label })
  const ledgerLabels = () => rows.locator(':scope > span:first-child').allTextContents()
  const dialog = page.getByRole('dialog')
  const screenshot = (locator, name) => process.env.SCOPE_COMPONENT_SCREENSHOT
    ? locator.screenshot({ path: `${process.env.SCOPE_COMPONENT_SCREENSHOT}.${name}.png` })
    : null
  const assertLedgerFits = async (name) => {
    for (const [width, label] of [[1280, 'desktop'], [390, 'phone'], [320, 'narrow-phone']]) {
      await page.setViewportSize({ width, height: 900 })
      const bounds = await card.boundingBox()
      assert(bounds.x >= 0 && bounds.x + bounds.width <= width, `${name} ledger fits on ${label}`)
      assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true, `${name} page does not scroll sideways on ${label}`)
      assert.equal(
        await rows.evaluateAll((nodes) => nodes.every((node) => {
          const rowBox = node.getBoundingClientRect()
          return Array.from(node.children).every((child) => {
            const box = child.getBoundingClientRect()
            return box.left >= rowBox.left - 0.5 && box.right <= rowBox.right + 0.5
          })
        })),
        true,
        `${name} rows are not clipped on ${label}`,
      )
      await screenshot(card, `ci-${name}-${label}`)
    }
    await page.setViewportSize({ width: 1280, height: 900 })
  }
  const assertDialogFits = async (name) => {
    for (const [width, height, label] of [[1280, 900, 'desktop'], [390, 844, 'phone'], [320, 640, 'narrow-phone']]) {
      await page.setViewportSize({ width, height })
      const bounds = await dialog.boundingBox()
      assert(bounds.x >= 0 && bounds.x + bounds.width <= width, `${name} dialog fits across on ${label}`)
      assert(bounds.y >= 0 && bounds.y + bounds.height <= height, `${name} dialog fits down on ${label}`)
      assert.equal(await dialog.evaluate((node) => node.scrollWidth <= node.clientWidth), true, `${name} dialog does not scroll sideways on ${label}`)
      await screenshot(dialog, `ci-${name}-dialog-${label}`)
    }
    await page.setViewportSize({ width: 1280, height: 900 })
  }

  const repositoryLink = card.getByRole('link', { name: 'octo/demo' })
  await repositoryLink.waitFor()
  assert.equal(await repositoryLink.getAttribute('href'), 'https://github.com/octo/demo')
  assert.equal(await card.getByText('@owner', { exact: true }).getAttribute('title'), 'Connected by @owner on Jan 01, 2026, 12:00 AM UTC.')
  await ci.getByText('Run GitHub Actions workflows on requests.', { exact: true }).waitFor()
  assert.deepEqual(await ledgerLabels(), ['Publish main', 'Workflows', 'Required checks', 'Review bots', 'Imports'])
  assert.equal(await card.locator('p').count(), 0)
  await assertLedgerFits('connected')

  await page.getByRole('button', { name: 'GitHub uninstalled elsewhere', exact: true }).click()
  await card.getByText('The Scope GitHub App was uninstalled from the GitHub account.').waitFor()
  await card.getByRole('button', { name: 'Reconnect', exact: true }).waitFor()
  assert.deepEqual(await ledgerLabels(), ['Required checks', 'Imports'])
  await assertLedgerFits('disconnected')
  await page.evaluate(() => window.calls.splice(0))
  const becamePublic = { configured: true, connection: { github_full_name: 'octo/demo', github_url: 'https://github.com/octo/demo', connected_by: null, connected_at_unix: 1, disconnected: null, public_on_github: true, public_confirmed: false, open_review_bot_pull_requests: false, review_request_comment: null, main_publication: { enabled: false, latest: null } }, required_checks: [], review_bots: [], unlisted_review_bots: [], can_confirm_public: true, can_publish_main: true, run_import_count: 50, run_import: null, issue_import_default_view: null, issue_import: null }
  await page.evaluate((github) => window.setFixtureGitHub(github), becamePublic)
  await card.getByRole('note').filter({ hasText: 'This GitHub repository became public, so Scope stopped sending requests outside the Public view there.' }).waitFor()
  const publishMain = row('Publish main').getByRole('switch', { name: 'Publish main to GitHub', exact: true })
  assert.equal(await publishMain.isDisabled(), true)
  const unconfirmedReason = 'This GitHub repository is public and not confirmed. Allow it above before publishing main.'
  assert.equal(await page.locator(`[id="${await publishMain.getAttribute('aria-describedby')}"]`).textContent(), unconfirmedReason)
  await assertLedgerFits('unconfirmed')
  await card.getByRole('button', { name: 'Allow these requests', exact: true }).click()
  await card.getByText('Public', { exact: true }).waitFor()
  assert.equal(await card.getByRole('note').count(), 0)
  assert.deepEqual(await page.evaluate(() => window.calls.splice(0)), [
    { confirmPublicGitHub: { owner: 'owner', repo: 'demo' } },
  ])

  const github = { configured: true, connection: { github_full_name: 'octo/demo', github_url: 'https://github.com/octo/demo', connected_by: null, connected_at_unix: 1, disconnected: null, public_on_github: false, public_confirmed: true, open_review_bot_pull_requests: false, review_request_comment: null, main_publication: { enabled: false, latest: null } }, required_checks: ['ci / test'], review_bots: [], unlisted_review_bots: [], can_confirm_public: true, can_publish_main: true, run_import_count: 50, run_import: null, issue_import_default_view: 'private', issue_import: null }
  await page.evaluate((github) => window.setFixtureGitHub(github), github)
  const publication = row('Publish main')
  await row('Required checks').getByText('ci / test', { exact: true }).waitFor()
  await publication.getByText('Off', { exact: true }).waitFor()
  assert.equal(await publishMain.getAttribute('aria-describedby'), null)
  assert.equal(await publishMain.isChecked(), false)
  await publishMain.click()
  assert.equal(await publishMain.isDisabled(), true)
  await page.evaluate(() => window.finishAction('main-publication'))
  await publication.getByText('Publishing', { exact: true }).waitFor()
  await publication.getByText('abcdef1', { exact: true }).waitFor()
  assert.equal(await publishMain.isChecked(), true)
  assert.equal(await publishMain.isDisabled(), false)
  assert.deepEqual(await page.evaluate(() => window.calls.splice(0)), [
    { setGitHubMainPublication: true },
  ])
  const retrying = { state: 'queued', commit_oid: 'abcdef1234567890abcdef1234567890abcdef12', error: 'GitHub answered 502', updated_at_unix: 1_767_225_600 }
  await page.evaluate((github) => window.setFixtureGitHub(github), { ...github, connection: { ...github.connection, main_publication: { enabled: true, latest: retrying } } })
  await publication.getByText('The last attempt failed: GitHub answered 502', { exact: true }).waitFor()
  assert.equal(await publication.getByRole('alert').count(), 0)
  await page.evaluate((github) => window.setFixtureGitHub(github), { ...github, connection: { ...github.connection, main_publication: { enabled: true, latest: { ...retrying, state: 'failed', error: 'GitHub main has commits Scope does not have.' } } } })
  await publication.getByRole('alert').filter({ hasText: 'GitHub main has commits Scope does not have.' }).waitFor()
  await publication.getByText('Failed', { exact: true }).waitFor()
  await assertLedgerFits('main-publication-failed')
  await page.evaluate((github) => window.setFixtureGitHub(github), { ...github, connection: { ...github.connection, main_publication: { enabled: true, latest: { ...retrying, state: 'succeeded', error: null } } } })
  await publication.getByText('Jan 1', { exact: true }).waitFor()
  await page.evaluate((github) => window.setFixtureGitHub(github), { ...github, can_publish_main: false })
  const notAllowed = 'Only a maintainer who reads the full view and can change file visibility can turn this on.'
  await publication.getByText(notAllowed, { exact: true }).waitFor()
  assert.equal(await publishMain.isDisabled(), true)
  await assertLedgerFits('main-publication-blocked')
  await page.evaluate((github) => window.setFixtureGitHub(github), github)
  assert.equal(await publishMain.isDisabled(), false)
  assert.equal(await card.locator('p').count(), 0)

  const testConnection = card.getByRole('button', { name: 'Test connection', exact: true })
  await testConnection.click()
  assert.equal(await testConnection.isDisabled(), true)
  await page.evaluate(() => window.finishAction('connection-test'))
  const tested = card.getByRole('list', { name: 'Connection test results' })
  await tested.getByText('The Scope GitHub App is missing checks (read).', { exact: false }).waitFor()
  assert.equal(await tested.getByRole('listitem').count(), 3)
  assert.equal(await testConnection.isDisabled(), false)
  await assertLedgerFits('connection-test')
  await card.getByRole('button', { name: 'Dismiss', exact: true }).click()
  assert.equal(await tested.count(), 0)
  assert.deepEqual(await page.evaluate(() => window.calls.splice(0)), [
    { testGitHubConnection: { owner: 'owner', repo: 'demo' } },
  ])

  const workflows = row('Workflows')
  await workflows.getByText('1 / 3 run', { exact: true }).waitFor()
  await workflows.getByText('2 skipped', { exact: true }).waitFor()
  const inspect = workflows.getByRole('button', { name: 'Inspect', exact: true })
  await inspect.click()
  await dialog.getByRole('heading', { name: 'Workflows on requests' }).waitFor()
  await dialog.getByText('1 of 3 workflows on main run on Scope requests.', { exact: true }).waitFor()
  await dialog.getByRole('button', { name: 'Check GitHub again', exact: true }).waitFor()
  const notRun = dialog.getByRole('button', { name: 'Not run on requests', exact: false })
  assert.equal(await notRun.getAttribute('aria-expanded'), 'false')
  assert.equal(await dialog.getByText("branches: ['scope/**']", { exact: false }).count(), 0)
  await notRun.click()
  await dialog.getByText("branches: ['scope/**']", { exact: false }).waitFor()
  const notRunList = dialog.getByRole('list', { name: 'Not run on requests' })
  assert.deepEqual(await notRunList.locator('[title]').allTextContents(), ['release.yml', 'nightly-backup.yml'])
  assert.equal(
    await notRunList.getByRole('link', { name: 'Open release.yml on GitHub' }).getAttribute('href'),
    'https://github.com/octo/demo/blob/main/.github/workflows/release.yml',
  )
  await assertDialogFits('workflows')
  const workflowSearch = dialog.getByRole('searchbox', { name: 'Find a workflow' })
  await workflowSearch.fill('BACKUP')
  const matching = dialog.getByRole('list', { name: 'Matching workflows' })
  assert.deepEqual(await matching.locator('[title]').allTextContents(), ['nightly-backup.yml'])
  await matching.getByText("No trigger for Scope's request branches. Add a push trigger for `scope/**`.", { exact: true }).waitFor()
  await workflowSearch.fill('pull_request')
  assert.deepEqual(await matching.locator('[title]').allTextContents(), ['ci.yml'])
  await workflowSearch.fill('deploy')
  await dialog.getByText('No workflow on main matches “deploy”.', { exact: true }).waitFor()
  await workflowSearch.press('Escape')
  await notRunList.waitFor()
  assert.equal(await dialog.count(), 1)
  await page.keyboard.press('Escape')
  await dialog.waitFor({ state: 'detached' })
  await page.waitForFunction((node) => node === document.activeElement, await inspect.elementHandle())

  const requiredChecks = row('Required checks')
  await requiredChecks.getByRole('img', { name: 'A required result may not report on requests' }).waitFor()
  await requiredChecks.getByRole('button', { name: 'Edit', exact: true }).click()
  await dialog.getByRole('heading', { name: 'Required checks' }).waitFor()
  await dialog.getByText('Saved requirements apply to future pushes.', { exact: false }).waitFor()
  const saveRequirements = dialog.getByRole('button', { name: 'Save requirements', exact: true })
  assert.equal(await saveRequirements.isDisabled(), true)
  const results = dialog.getByRole('list', { name: 'Results required before merge' })
  assert.deepEqual(await results.evaluate((node) => [getComputedStyle(node).maxHeight, getComputedStyle(node).overflowY]), ['256px', 'auto'])
  const checkNames = () => results.locator('span.font-mono').allTextContents()
  const longName = 'test / unit and integration on every supported platform'
  assert.deepEqual(await checkNames(), ['lint', longName, 'ci / test'])
  await dialog.getByRole('textbox', { name: 'Exact result name' }).fill(' lint ')
  await dialog.getByRole('button', { name: 'Add', exact: true }).click()
  assert.equal(await results.getByRole('checkbox', { name: 'lint', exact: false }).isChecked(), true)
  assert.equal(await dialog.getByRole('textbox', { name: 'Exact result name' }).inputValue(), '')
  assert.deepEqual(await page.evaluate(() => window.calls.splice(0)), [])
  await dialog.getByRole('radio', { name: 'Selected', exact: true }).click()
  assert.deepEqual(await checkNames(), ['lint', 'ci / test'])
  const checkFilter = dialog.getByRole('searchbox', { name: 'Filter checks' })
  await checkFilter.fill('CI /')
  assert.deepEqual(await checkNames(), ['ci / test'])
  await checkFilter.fill('nothing')
  await dialog.getByText('No results match.', { exact: true }).waitFor()
  await checkFilter.press('Escape')
  assert.equal(await dialog.count(), 1)
  await dialog.getByRole('radio', { name: 'All', exact: true }).click()
  assert.deepEqual(await checkNames(), ['lint', longName, 'ci / test'])
  const absent = results.getByRole('checkbox', { name: 'ci / test', exact: false })
  assert.equal(await absent.isChecked(), true)
  await absent.locator('..').getByText('Not found in workflows or on GitHub', { exact: true }).waitFor()
  await results.getByText('Runs only when its condition holds, required on GitHub', { exact: true }).waitFor()
  const lint = results.getByRole('checkbox', { name: 'lint', exact: false })
  await results.getByRole('checkbox', { name: longName, exact: false }).check()
  await assertDialogFits('required-checks')
  await saveRequirements.click()
  assert.equal(await dialog.getByRole('button', { name: 'Saving…', exact: true }).isDisabled(), true)
  assert.equal(await absent.isDisabled(), true)
  await page.evaluate(() => window.finishAction('required-checks', 'Requirements denied by fixture'))
  await dialog.getByRole('alert').filter({ hasText: 'Requirements denied by fixture' }).waitFor()
  assert.equal(await absent.isChecked(), true)
  assert.equal(await results.getByRole('checkbox', { name: longName, exact: false }).isChecked(), true)
  await saveRequirements.click()
  await page.evaluate(() => window.finishAction('required-checks'))
  await dialog.getByText('Requirements saved for future pushes.', { exact: true }).waitFor()
  assert.equal(await saveRequirements.isDisabled(), true)
  assert.deepEqual(await page.evaluate(() => window.calls.splice(0)), [
    { setGitHubRequiredChecks: ['ci / test', 'lint', longName] },
    { setGitHubRequiredChecks: ['ci / test', 'lint', longName] },
  ])
  await absent.uncheck()
  assert.deepEqual(await page.evaluate(() => window.calls.splice(0)), [])
  await saveRequirements.click()
  await page.evaluate(() => window.finishAction('required-checks'))
  await absent.waitFor({ state: 'detached' })
  assert.deepEqual(await page.evaluate(() => window.calls.splice(0)), [
    { setGitHubRequiredChecks: ['lint', longName] },
  ])
  await lint.uncheck()
  await page.evaluate(() => {
    const github = window.fixtureGitHub()
    window.setFixtureGitHub({ ...github, required_checks: [...github.required_checks, 'remote result'] })
  })
  await dialog.getByText('Requirements changed while you were editing.', { exact: false }).waitFor()
  assert.equal(await lint.isChecked(), false)
  const remote = results.getByRole('checkbox', { name: 'remote result', exact: false })
  assert.equal(await remote.isChecked(), false)
  await dialog.getByRole('button', { name: 'Use saved requirements', exact: true }).click()
  assert.equal(await lint.isChecked(), true)
  assert.equal(await remote.isChecked(), true)
  assert.equal(await saveRequirements.isDisabled(), true)
  await dialog.getByRole('button', { name: 'Close', exact: true }).click()
  await dialog.waitFor({ state: 'detached' })
  await requiredChecks.getByText('lint', { exact: true }).waitFor()
  await requiredChecks.getByText('+2', { exact: true }).waitFor()
  await page.evaluate((longName) => {
    window.setFixtureGitHub({ ...window.fixtureGitHub(), required_checks: [longName, 'lint'] })
  }, longName)
  const firstRequirement = requiredChecks.getByText(longName, { exact: true })
  await firstRequirement.waitFor()
  assert.equal(await requiredChecks.getByRole('img', { name: 'A required result may not report on requests' }).count(), 0)
  await page.setViewportSize({ width: 320, height: 900 })
  assert.equal(await firstRequirement.evaluate((node) => node.scrollWidth > node.clientWidth), true)
  await assertLedgerFits('required-checks-long')
  await page.evaluate(() => window.setFixtureGitHub({ ...window.fixtureGitHub(), required_checks: [] }))
  await requiredChecks.getByText('None', { exact: true }).waitFor()

  const reviewBotsRow = row('Review bots')
  await reviewBotsRow.getByText('PRs off', { exact: true }).waitFor()
  await reviewBotsRow.getByText('0 bots', { exact: true }).waitFor()
  await reviewBotsRow.getByRole('button', { name: 'Configure', exact: true }).click()
  await dialog.getByRole('heading', { name: 'Review bots' }).waitFor()
  await dialog.getByText('Scope imports GitHub reviews from these bots and from GitHub users who can write to the repository. A required bot must finish reviewing the latest commit before a request merges.', { exact: true }).waitFor()
  await dialog.getByText('No review bots listed.', { exact: true }).waitFor()
  const addReviewBots = dialog.getByRole('textbox', { name: 'Add review bots', exact: true })
  const addReviewBot = dialog.getByRole('button', { name: 'Add', exact: true })
  assert.equal(await addReviewBot.isDisabled(), true)
  await addReviewBots.fill('greptile-apps[bot], octocat')
  await addReviewBot.click()
  await dialog.getByRole('alert').filter({ hasText: '"octocat" is not a bot.' }).waitFor()
  assert.equal(await addReviewBots.getAttribute('aria-invalid'), 'true')
  assert.deepEqual(await page.evaluate(() => window.calls.splice(0)), [])
  await addReviewBots.fill('')
  await addReviewBots.evaluate((input) => {
    const clipboardData = new DataTransfer()
    clipboardData.setData('text/plain', 'greptile-apps[bot]\nchatgpt-codex-connector[bot]')
    input.dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData }))
  })
  assert.equal(await dialog.getByRole('alert').filter({ hasText: 'is not a bot' }).count(), 0)
  await addReviewBot.click()
  await page.keyboard.press('Escape')
  assert.equal(await dialog.count(), 0)
  await reviewBotsRow.getByRole('button', { name: 'Configure', exact: true }).click()
  await dialog.waitFor()
  assert.equal(await addReviewBots.isDisabled(), true)
  await page.evaluate(() => window.finishAction('review-bots'))
  const listedBots = dialog.getByRole('list', { name: 'Listed bots', exact: true })
  await listedBots.getByText('chatgpt-codex-connector[bot]', { exact: true }).waitFor()
  assert.equal(await addReviewBots.isDisabled(), false)
  assert.equal(await addReviewBots.inputValue(), '')
  assert.deepEqual(await page.evaluate(() => window.calls.splice(0)), [
    { setGitHubReviewBots: [{ login: 'greptile-apps[bot]', required: false }, { login: 'chatgpt-codex-connector[bot]', required: false }] },
  ])
  const requiredOnlyWithPullRequests = dialog.getByText('Required bots hold merges only while Open pull requests for review bots is on.', { exact: true })
  await requiredOnlyWithPullRequests.waitFor()
  const greptileRequired = listedBots.getByRole('checkbox', { name: 'Require greptile-apps[bot]', exact: true })
  assert.equal(await greptileRequired.isChecked(), false)
  await greptileRequired.click()
  await page.evaluate(() => window.finishAction('review-bots'))
  await page.waitForFunction(() => window.fixtureGitHub().review_bots[0]?.required === true)
  assert.equal(await greptileRequired.isChecked(), true)
  assert.deepEqual(await page.evaluate(() => window.calls.splice(0)), [
    { setGitHubReviewBots: [{ login: 'greptile-apps[bot]', required: true }, { login: 'chatgpt-codex-connector[bot]', required: false }] },
  ])
  await addReviewBots.fill('Greptile-Apps[bot]')
  await addReviewBot.click()
  await dialog.getByRole('alert').filter({ hasText: 'Greptile-Apps[bot] is listed twice.' }).waitFor()
  await addReviewBots.fill('octo-reviewer[bot]')
  await addReviewBot.click()
  await page.evaluate(() => window.finishAction('review-bots'))
  await listedBots.getByText('octo-reviewer[bot]', { exact: true }).waitFor()
  await listedBots.getByRole('button', { name: 'Remove chatgpt-codex-connector[bot]', exact: true }).click()
  await page.evaluate(() => window.finishAction('review-bots'))
  await listedBots.getByText('chatgpt-codex-connector[bot]', { exact: true }).waitFor({ state: 'detached' })
  assert.equal(await greptileRequired.isChecked(), true)
  assert.deepEqual(await page.evaluate(() => window.calls.splice(0)), [
    { setGitHubReviewBots: [{ login: 'greptile-apps[bot]', required: true }, { login: 'chatgpt-codex-connector[bot]', required: false }, { login: 'octo-reviewer[bot]', required: false }] },
    { setGitHubReviewBots: [{ login: 'greptile-apps[bot]', required: true }, { login: 'octo-reviewer[bot]', required: false }] },
  ])
  await page.evaluate(() => {
    const github = window.fixtureGitHub()
    window.setFixtureGitHub({
      ...github,
      review_bots: [{ login: 'octo-reviewer[bot]', required: true }],
      unlisted_review_bots: [{
        login: 'greptile-apps[bot]',
        avatar_url: null,
        review_count: 3,
        pull_request_count: 2,
        last_skipped_at_unix: Math.floor(Date.now() / 1000) - 2 * 60 * 60,
      }],
    })
  })
  await reviewBotsRow.getByText('1 skipped', { exact: true }).waitFor()
  assert.equal(await listedBots.getByRole('checkbox', { name: 'Require octo-reviewer[bot]', exact: true }).isChecked(), true)
  const unlistedBots = dialog.getByRole('list', { name: 'Not listed', exact: true })
  await unlistedBots.getByText('Skipped 3 reviews on 2 pull requests, most recently 2 hours ago', { exact: true }).waitFor()
  await assertDialogFits('review-bots')
  await unlistedBots.getByRole('button', { name: 'List greptile-apps[bot]', exact: true }).click()
  await page.evaluate(() => window.finishAction('review-bots'))
  await page.waitForFunction(() => window.fixtureGitHub().unlisted_review_bots.length === 0)
  assert.equal(await unlistedBots.count(), 0)
  assert.deepEqual(await page.evaluate(() => window.calls.splice(0)), [
    { setGitHubReviewBots: [{ login: 'octo-reviewer[bot]', required: true }, { login: 'greptile-apps[bot]', required: false }] },
  ])
  const reviewPullRequests = dialog.getByRole('switch', { name: 'Open pull requests for review bots' })
  assert.equal(await reviewPullRequests.isChecked(), false)
  await reviewPullRequests.click()
  assert.equal(await reviewPullRequests.isDisabled(), true)
  await page.evaluate(() => window.finishAction('review-bot-pull-requests'))
  await page.waitForFunction(() => window.fixtureGitHub().connection.open_review_bot_pull_requests === true)
  assert.equal(await reviewPullRequests.isChecked(), true)
  assert.equal(await requiredOnlyWithPullRequests.count(), 0)
  assert.equal(await reviewPullRequests.isDisabled(), false)
  const reviewComment = dialog.getByRole('textbox', { name: 'Review request comment' })
  const saveComment = dialog.getByRole('button', { name: 'Save', exact: true })
  assert.equal(await reviewComment.inputValue(), '')
  assert.equal(await saveComment.isDisabled(), true)
  await reviewComment.fill('x'.repeat(501))
  await dialog.getByText('Keep it to 500 characters.', { exact: true }).waitFor()
  assert.equal(await saveComment.isDisabled(), true)
  await reviewComment.fill(' @bot review ')
  await saveComment.click()
  assert.equal(await reviewComment.isDisabled(), true)
  await page.evaluate(() => window.finishAction('review-request-comment', 'Comment denied by fixture'))
  await dialog.getByRole('alert').filter({ hasText: 'Comment denied by fixture' }).waitFor()
  assert.equal(await reviewComment.inputValue(), ' @bot review ')
  await saveComment.click()
  await page.evaluate(() => window.finishAction('review-request-comment'))
  await page.waitForFunction(() => window.fixtureGitHub().connection.review_request_comment === '@bot review')
  await page.waitForFunction(() => [...document.querySelectorAll('[role="dialog"] input')].some((input) => input.value === '@bot review'))
  assert.equal(await saveComment.isDisabled(), true)
  assert.deepEqual(await page.evaluate(() => window.calls.splice(0)), [
    { setGitHubReviewBotPullRequests: true },
    { setGitHubReviewRequestComment: ' @bot review ' },
    { setGitHubReviewRequestComment: ' @bot review ' },
  ])
  await page.mouse.click(4, 4)
  await dialog.waitFor({ state: 'detached' })
  await reviewBotsRow.getByText('PRs on', { exact: true }).waitFor()
  await reviewBotsRow.getByText('2 bots', { exact: true }).waitFor()
  assert.equal(await reviewBotsRow.getByText('1 skipped', { exact: true }).count(), 0)

  const imports = row('Imports')
  await imports.getByText('50 recent runs', { exact: true }).waitFor()
  await imports.getByRole('button', { name: 'Import', exact: true }).click()
  await dialog.getByRole('heading', { name: 'GitHub imports' }).waitFor()
  const recentRuns = dialog.getByRole('spinbutton', { name: 'Recent runs to import' })
  const save = dialog.getByRole('button', { name: 'Save', exact: true })
  const importNow = dialog.getByRole('button', { name: 'Import now', exact: true })
  assert.equal(await recentRuns.inputValue(), '50')
  assert.equal(await save.isDisabled(), true)
  await recentRuns.fill('1001')
  await dialog.getByText('Enter a whole number from 0 to 1000.', { exact: true }).waitFor()
  assert.equal(await save.isDisabled(), true)
  await recentRuns.fill('200')
  await save.click()
  await page.evaluate(() => window.finishAction('run-import-count'))
  await page.waitForFunction(() => window.fixtureGitHub().run_import_count === 200)
  assert.equal(await recentRuns.inputValue(), '200')
  await imports.getByText('200 recent runs', { exact: true }).waitFor()
  await importNow.click()
  await page.evaluate(() => window.finishAction('run-import'))
  await dialog.getByText('Importing up to 200 runs from GitHub.', { exact: true }).waitFor()
  await imports.getByText('Importing runs', { exact: true }).waitFor()
  assert.equal(await importNow.isDisabled(), true)
  const imported = (runImport) => page.evaluate((runImport) => {
    const github = window.fixtureGitHub()
    window.setFixtureGitHub({ ...github, run_import: { ...github.run_import, ...runImport } })
  }, runImport)
  await imported({ error: 'GitHub answered 502 Bad Gateway for /repos/octo/demo/actions/runs: Server Error' })
  await dialog.getByText('Import failed: GitHub answered 502 Bad Gateway for /repos/octo/demo/actions/runs: Server Error. Retrying.', { exact: true }).waitFor()
  await imports.getByText('Retrying run import', { exact: true }).waitFor()
  assert.equal(await importNow.isDisabled(), false)
  await imported({ state: 'succeeded', error: null, imported_count: 200, finished_at_unix: 4 })
  await dialog.getByText('Imported 200 runs.', { exact: true }).waitFor()
  assert.equal(await imports.getByText('Retrying run import', { exact: true }).count(), 0)
  assert.deepEqual(await page.evaluate(() => window.calls.splice(0)), [
    { setGitHubRunImportCount: 200 },
    { startGitHubRunImport: { owner: 'owner', repo: 'demo' } },
  ])

  const issueView = dialog.getByRole('combobox', { name: 'View', exact: true })
  const importIssues = dialog.getByRole('button', { name: 'Import open issues', exact: true })
  assert.equal(await issueView.inputValue(), 'private')
  for (const defaultView of ['public', 'private']) {
    await page.evaluate((defaultView) => {
      window.setFixtureGitHub({ ...window.fixtureGitHub(), issue_import_default_view: defaultView })
    }, defaultView)
    await page.waitForFunction((defaultView) => document.querySelector('[role="dialog"] select')?.value === defaultView, defaultView)
  }
  await issueView.selectOption('public')
  await importIssues.click()
  assert.equal(await importIssues.isDisabled(), true)
  await page.evaluate(() => window.finishAction('issue-import'))
  await dialog.getByText('Waiting to import open issues into the Public view.', { exact: true }).waitFor()
  await imports.getByText('Importing issues', { exact: true }).waitFor()
  assert.equal(await importIssues.isDisabled(), true)
  const issuesImported = (issueImport) => page.evaluate((issueImport) => {
    const github = window.fixtureGitHub()
    window.setFixtureGitHub({ ...github, issue_import: { ...github.issue_import, ...issueImport } })
  }, issueImport)
  await issuesImported({ state: 'running', imported_count: 12, already_imported_count: 30 })
  await dialog.getByText('12 issues imported. 30 issues already had a request.').waitFor()
  await issuesImported({
    state: 'failed',
    error: "The Scope GitHub App is missing issues (read). Accept its requested permissions in GitHub's installation settings. Then import again.",
    finished_at_unix: 4,
  })
  await dialog.getByText('Import failed: The Scope GitHub App is missing issues (read).', { exact: false }).waitFor()
  await imports.getByText('Issue import failed', { exact: true }).waitFor()
  assert.equal(await importIssues.isDisabled(), false)
  await assertDialogFits('imports')
  await issuesImported({
    state: 'succeeded',
    imported_count: 12,
    skipped_issues: [
      { number: 142, reason: 'A request named gh-142 already exists.' },
      { number: 150, reason: 'GitHub no longer has this issue.' },
    ],
    error: null,
  })
  await dialog.getByText('12 issues imported. 30 issues already had a request. 2 issues could not be imported:').waitFor()
  assert.deepEqual(await dialog.getByRole('listitem').filter({ hasText: /^#1\d\d/ }).allTextContents(), [
    '#142A request named gh-142 already exists.',
    '#150GitHub no longer has this issue.',
  ])
  assert.deepEqual(await page.evaluate(() => window.calls.splice(0)), [{ startGitHubIssueImport: 'public' }])
  await page.keyboard.press('Escape')
  await dialog.waitFor({ state: 'detached' })
  assert.equal(await card.locator('p').count(), 0)
  await assertLedgerFits('settled')

  await requiredChecks.getByRole('button', { name: 'Edit', exact: true }).click()
  await dialog.getByRole('textbox', { name: 'Exact result name' }).fill('old connection result')
  await dialog.getByRole('button', { name: 'Add', exact: true }).click()
  await page.evaluate(() => {
    const github = window.fixtureGitHub()
    window.setFixtureGitHub({
      ...github,
      connection: {
        ...github.connection,
        github_full_name: 'octo/replacement',
        github_url: 'https://github.com/octo/replacement',
        connected_at_unix: github.connection.connected_at_unix + 1,
      },
      required_checks: ['replacement result'],
    })
  })
  await dialog.waitFor({ state: 'detached' })
  await requiredChecks.getByRole('button', { name: 'Edit', exact: true }).click()
  assert.equal(await dialog.getByRole('checkbox', { name: 'old connection result', exact: false }).count(), 0)
  assert.equal(await dialog.getByRole('checkbox', { name: 'replacement result', exact: false }).isChecked(), true)
  assert.equal(await saveRequirements.isDisabled(), true)
  await page.keyboard.press('Escape')
  await dialog.waitFor({ state: 'detached' })

  await card.getByRole('button', { name: 'Disconnect', exact: true }).click()
  assert.equal(await card.getByRole('button', { name: 'Disconnect', exact: true }).isDisabled(), true)
  await page.evaluate(() => window.finishAction('disconnect-github'))
  await card.getByText('Not connected to GitHub.').waitFor()
  assert.deepEqual(await ledgerLabels(), [])
  await card.getByRole('button', { name: 'Connect GitHub', exact: true }).click()
  await page.waitForFunction(() => location.hash === '#github-authorize')
  assert.deepEqual(await page.evaluate(() => window.calls.splice(0)), [
    { disconnectGitHub: { owner: 'owner', repo: 'demo' } },
    { startGitHubAuthorization: { owner: 'owner', repo: 'demo' } },
  ])

  const alice = page.getByRole('listitem').filter({ hasText: 'alice@example.com' })
  const bob = page.getByRole('listitem').filter({ hasText: 'bob@example.com' })
  await alice.getByRole('switch', { name: 'Change file visibility' }).click()
  await bob.getByRole('switch', { name: 'Push changes' }).click()
  assert.equal(await alice.getByRole('switch').first().isDisabled(), true)
  assert.equal(await bob.getByRole('switch').first().isDisabled(), true)
  await page.evaluate(() => window.finishAction('alice'))
  await page.waitForFunction(() => [...document.querySelectorAll('li')].find(node => node.textContent.includes('alice@example.com')).querySelector('[role="switch"]').disabled === false)
  assert.equal(await bob.getByRole('switch').first().isDisabled(), true)
  assert.equal(await page.evaluate(() => window.calls[0].permissions.can_change_file_visibility), true)
  assert.equal(await alice.getByRole('switch', { name: 'Change file visibility' }).isChecked(), true)
  await page.evaluate(() => window.finishAction('bob'))
  await alice.getByRole('switch', { name: 'Push changes' }).click()
  await bob.getByRole('switch', { name: 'Change file visibility' }).click()
  await page.evaluate(() => window.finishAction('bob'))
  assert.equal(await alice.getByRole('switch').first().isDisabled(), true)
  await page.evaluate(() => window.finishAction('alice'))
  assert.deepEqual(await page.evaluate(() => window.calls.filter(call => call.member_user_id === 'alice').at(-1).permissions), { can_push: true, can_change_file_visibility: true, view: 'private' })
  await bob.getByRole('combobox', { name: 'View' }).selectOption('public')
  await page.evaluate(() => window.finishAction('bob'))
  await page.waitForFunction(() => [...document.querySelectorAll('li')].find(node => node.textContent.includes('bob@example.com')).querySelector('select').value === 'public')
  assert.equal(await bob.getByRole('switch', { name: 'Push changes' }).isDisabled(), false)
  assert.equal(await bob.getByRole('switch', { name: 'Change file visibility' }).isDisabled(), true)
  await bob.getByText('Pushes to main land as an auto-merged request in this view.', { exact: false }).waitFor()
  await bob.getByText('Changing file visibility needs the Private view.', { exact: true }).waitFor()
  assert.deepEqual(await page.evaluate(() => window.calls.filter(call => call.member_user_id === 'bob').at(-1).permissions), { can_push: true, can_change_file_visibility: false, view: 'public' })

  await page.getByRole('button', { name: 'Create login command', exact: true }).click()
  await page.getByRole('button', { name: 'Revoke session-a', exact: true }).click()
  await page.getByRole('button', { name: 'Revoke session', exact: true }).click()
  await page.evaluate(() => window.finishAction('session-a'))
  assert.equal(await page.getByRole('button', { name: 'Create login command', exact: true }).isDisabled(), true)
  await page.evaluate(() => window.finishAction('grant'))
  await page.getByRole('button', { name: 'Create login command', exact: true }).click()
  await page.getByRole('button', { name: 'Revoke session-b', exact: true }).click()
  await page.getByRole('button', { name: 'Revoke session', exact: true }).click()
  await page.evaluate(() => window.finishAction('grant'))
  assert.equal(await page.getByRole('button', { name: 'Revoke session-b', exact: true }).isDisabled(), true)
  await page.evaluate(() => window.finishAction('session-b'))

  await page.getByRole('button', { name: 'Invite member', exact: true }).click()
  await page.getByLabel('Email address').fill('new@example.com')
  await page.getByRole('button', { name: 'Send invitation', exact: true }).click()
  await page.getByRole('dialog').waitFor({ state: 'detached' })
  const invitation = page.locator('main li', { hasText: 'new@example.com' })
  await invitation.getByText(/^Email sent · Expires /).waitFor()
  assert.deepEqual(await page.evaluate(() => window.calls.at(-1)), {
    email: 'new@example.com', owner: 'owner', repo: 'demo',
    permissions: { can_push: false, can_change_file_visibility: false, view: 'private' },
  })
  await invitation.getByRole('button', { name: 'Copy link', exact: true }).click()
  await page.getByText('https://example.com/invites/new-token', { exact: true }).waitFor()
  await page.setViewportSize({ width: 390, height: 844 })
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false)
  if (process.env.SCOPE_COMPONENT_SCREENSHOT) await page.screenshot({ path: process.env.SCOPE_COMPONENT_SCREENSHOT, fullPage: true })
  await page.setViewportSize({ width: 1024, height: 768 })
  await page.locator('iframe').waitFor()
  const first = await page.locator('iframe').elementHandle()
  const source = page.locator('diffs-container pre').filter({ hasText: '<h1>Test preview</h1>' })
  await page.getByRole('button', { name: 'Toggle source' }).click()
  await source.waitFor()
  const paint = () => source.evaluate((pre) => ({
    background: getComputedStyle(pre).backgroundColor,
    tokens: new Set([...pre.querySelectorAll('[data-line] span')].map((span) => getComputedStyle(span).color)).size,
  }))
  const light = await paint()
  assert.equal(light.background, await page.evaluate(() => getComputedStyle(document.body).backgroundColor))
  assert.ok(light.tokens > 1, 'HTML source is not highlighted')
  await page.getByRole('button', { name: 'Toggle theme' }).click()
  await page.waitForFunction(([pre, background]) => getComputedStyle(pre).backgroundColor !== background,
    [await source.elementHandle(), light.background])
  const dark = await paint()
  assert.equal(dark.background, await page.evaluate(() => getComputedStyle(document.body).backgroundColor))
  await page.getByRole('button', { name: 'Toggle theme' }).click()
  await page.getByRole('button', { name: 'Toggle source' }).click()
  await source.waitFor({ state: 'detached' })
  assert.equal(await first.evaluate(node => node === document.querySelector('iframe')), true)
  await page.getByRole('button', { name: 'Toggle theme' }).click()
  await page.frameLocator('iframe').getByRole('heading', { name: 'Test preview' }).waitFor()
  assert.equal(await first.evaluate(node => node.isConnected), false)
  assert.equal(await page.locator('iframe').count(), 1)
  const close = page.getByTitle('Close Two.html', { exact: true })
  await close.locator('..').hover()
  await page.waitForFunction(() => [...document.querySelectorAll('button')].some((node) =>
    node.title === 'Close Two.html' &&
    getComputedStyle(node).opacity === '1'))
  assert.equal(await close.evaluate(node => getComputedStyle(node).opacity), '1')
  await close.tap()
  assert.equal(await page.getByRole('tab', { name: 'Two.html' }).count(), 0)
  await page.getByLabel('Description', { exact: true }).fill('Draft for demo only')
  await page.getByRole('button', { name: 'Other repository settings', exact: true }).click()
  assert.equal(await page.getByLabel('Description', { exact: true }).inputValue(), 'Other repository description')
  await page.getByRole('button', { name: 'Save details', exact: true }).click()
  await page.getByText('Details saved.', { exact: true }).waitFor()
  assert.deepEqual(await page.evaluate(() => window.calls.at(-1)), {
    owner: 'owner', repo: 'other', description: 'Other repository description', website_url: '',
  })

  const revision = page.getByLabel('Selected revision')
  const loads = page.getByLabel('Revision loads')
  await revision.filter({ hasText: 'user_clerk_original:private' }).waitFor()
  assert.equal(await loads.textContent(), '1')
  await page.getByRole('button', { name: 'Toggle changes', exact: true }).click()
  await page.getByRole('button', { name: 'Toggle changes', exact: true }).click()
  assert.equal(await revision.textContent(), 'user_clerk_original:private')
  await page.getByRole('button', { name: 'Invalidate changes', exact: true }).click()
  await loads.filter({ hasText: '2' }).waitFor()
  assert.equal(await revision.textContent(), 'user_clerk_original:private')
  await page.getByRole('button', { name: 'Switch changes viewer', exact: true }).click()
  await revision.filter({ hasText: 'user_clerk_other:private' }).waitFor()
  assert.equal(await loads.textContent(), '3')
  await page.getByRole('button', { name: 'Switch changes access', exact: true }).click()
  await revision.filter({ hasText: 'user_clerk_other:public' }).waitFor()
  assert.equal(await loads.textContent(), '4')
  assert.deepEqual(errors, [])
})
