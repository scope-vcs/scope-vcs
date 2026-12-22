import assert from 'node:assert/strict'
import { baseUrl } from '../smoke/browser-smoke.mjs'

export async function reviewVisibility(page, repoPath, runId) {
  const settings = `${baseUrl}${repoPath}/settings?section=visibility`
  const button = (name) => page.getByRole('button', { name, exact: true })
  const reason = page.getByLabel('Why should access change?')
  const zone = page.getByLabel('Zone for rule 1', { exact: true })
  await page.goto(settings)
  await button('Propose changes').click()
  await zone.selectOption('public')
  await reason.fill('Share the internal notes')
  await button('Open request').click()
  const notes = page.getByRole('listitem').filter({ has: page.getByText('/internal/notes.md', { exact: true }) })
  await notes.getByText('New readers · Public', { exact: true }).waitFor()
  const original = page.url()

  await page.getByRole('link', { name: 'All requests' }).click()
  await button('Propose changes').click()
  await button('Add rule').click()
  const path = `/future-${runId}.md`
  await page.getByLabel(/Path for rule/).last().fill(path)
  await page.getByLabel(/Zone for rule/).last().selectOption('private')
  await reason.fill('Keep future plans private')
  await button('Open request').click()
  await page.getByText(path, { exact: true }).waitFor()
  await page.getByRole('heading', { name: /^0 current files affected/ }).waitFor()
  const review = await page.context().newPage()
  try {
    await review.goto(page.url())
    await page.goto(settings)
    await button('Propose changes').click()
    await zone.selectOption('public')
    await reason.fill('Work in progress')
    await page.getByRole('button', { name: 'Open request', disabled: false }).waitFor()
    await review.getByRole('button', { name: 'Approve and apply' }).click()
    await review.getByText(/Approved by/).waitFor()
    await page.getByRole('button', { name: 'Reset to latest rules' }).waitFor()
    assert.equal(await reason.inputValue(), 'Work in progress')
    assert.equal(await reason.evaluate(input => input === document.activeElement), true)
    assert.equal(await zone.inputValue(), 'public')
    assert.equal(await button('Open request').isDisabled(), true)
  } finally {
    await review.close()
  }

  await page.goto(original)
  await page.getByText(/Approval requires a new review/).waitFor()
  assert.equal(await button('Approve and apply').isDisabled(), true)
  assert.equal(await button('Open a new request with these rules').count(), 0)
  await button('Decline').click()
  await page.getByText(/Declined by/).waitFor()
  await page.reload()
  await page.getByText(/Declined by/).waitFor()
}
