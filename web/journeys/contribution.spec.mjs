import assert from 'node:assert/strict'
import { existsSync } from 'node:fs'
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { after, afterEach, before, test } from 'node:test'
import { chromium } from 'playwright'
import { assertNoHorizontalOverflow, baseUrl, waitForClientHydration } from '../smoke/browser-smoke.mjs'
import { serverFunctionName } from '../smoke/server-functions-smoke.mjs'
import { within } from '../smoke/within.mjs'
import { reviewVisibility } from './visibility.mjs'
import {
  apiFetch, cliActor, closeSession, collaborators, provisionClerkUsers, seedOwner, signIn, signInThroughForm,
} from './actors.mjs'

const runId = `${Date.now().toString(36)}-${process.pid}`
let repoPath
const requestApi = (id) => `/v1/repos${repoPath}/requests/${id}`
let browser, workspace
const cli = {}
const web = {}

before(async () => {
  await provisionClerkUsers()
  workspace = await mkdtemp(join(tmpdir(), 'scope-journey-'))
  const owner = await seedOwner()
  const repository = `${owner.handle}/update-demo`
  repoPath = `/${repository}`
  for (const [role, collaborator] of Object.entries({ ...collaborators, owner })) {
    cli[role] = await cliActor(workspace, collaborator, repository)
  }
  assert.equal(existsSync(join(cli.contributor.repo, 'internal/notes.md')), false)
  assert.equal(existsSync(join(cli.maintainer.repo, 'internal/notes.md')), true)
  browser = await chromium.launch({ headless: true })
  for (const [role, collaborator] of Object.entries(collaborators)) {
    web[role] = await signIn(browser, collaborator)
    await warmColdDevServer(web[role].page)
  }
})

afterEach(async (t) => {
  if (!t.passed) {
    const failures = join('.tmp/journey', t.name.replace(/\W+/g, '-'))
    await mkdir(failures, { recursive: true })
    for (const [role, { page }] of Object.entries(web)) {
      await page.screenshot({ path: join(failures, `${role}.png`), fullPage: true })
      await writeFile(join(failures, `${role}.aria.yml`), `${page.url()}\n${await page.locator('body').ariaSnapshot()}`)
    }
  }
  await web.maintainer?.page.setViewportSize({ width: 1280, height: 900 })
})

after(async () => {
  try {
    for (const session of Object.values(web)) await closeSession(session)
  } finally {
    await browser?.close()
    if (workspace) await rm(workspace, { recursive: true, force: true })
  }
  for (const session of Object.values(web)) assert.deepEqual(session.pageErrors, [])
})

async function submitRequest(name, path, content) {
  const { contributor } = cli
  const started = await contributor.scope('request', 'start', name)
  await writeFile(join(contributor.repo, path), content)
  await contributor.commit(`Add ${path}`)
  const pushed = await contributor.scope('request', 'push')
  await contributor.scope('request', 'submit', '--yes')
  return { id: started.request.id, head: pushed.request.change.head_oid }
}

async function warmColdDevServer(page) {
  await openRequest(page, 'req_demo_ready')
  const composer = page.getByRole('textbox', { name: 'Start a new discussion' })
  await composer.waitFor({ timeout: 120_000 })
  await waitForClientHydration(composer)
}

function openRequest(page, id) {
  return page.goto(`${baseUrl}${repoPath}/requests/${id}`)
}

async function clickAfterHydration(locator) {
  await waitForClientHydration(locator)
  await locator.click()
}

function waitForLifecycleBadge(page, label) {
  return page.locator('.request-workspace-detail').getByText(label, { exact: true }).filter({ visible: true }).waitFor()
}

async function syncMain(actor) {
  await actor.git('switch', 'main')
  await actor.scope('pull')
}

function thread(page, text) {
  return page.getByRole('region', { name: 'Request discussion' }).getByRole('article').filter({ hasText: text })
}

test('a custom Home follows the selected view after loading private files', async () => {
  const { page } = web.maintainer
  await page.goto(`${baseUrl}${repoPath}?preview=home`)
  const chooser = page.getByLabel('Preview a home on this device')
  await waitForClientHydration(chooser)
  await chooser.setInputFiles({ name: 'index.html', mimeType: 'text/html', buffer: Buffer.from('<scope-files/>') })
  const count = n => page.getByRole('link', { name: `${n} files`, exact: true })
  const files = actor => apiFetch(actor.token, `/v1/repos${repoPath}/files`)
  const [publicFiles, privateFiles] = await Promise.all([files(cli.contributor), files(cli.maintainer)])
  assert.ok(privateFiles.length > publicFiles.length, 'the maintainer can see additional private files')
  await count(privateFiles.length).waitFor()
  await page.getByRole('button', { name: 'Viewing as' }).click()
  await page.getByRole('menuitemradio', { name: 'Public', exact: true }).click()
  await count(publicFiles.length).waitFor()
  await page.getByRole('button', { name: 'Standard home' }).click()
  await page.getByRole('link', { name: 'Review', exact: true }).waitFor()
  assert.equal(await page.locator('.standard-home a[href$="/runs"]').count(), 0)
  await page.getByRole('button', { name: 'Custom home' }).click()
  await count(publicFiles.length).waitFor()
})

test('a CLI contribution is discussed and merged in the browser', async () => {
  const path = `journey-${runId}.txt`
  const name = `journey-${runId}`
  const { id, head } = await submitRequest(name, path, 'contributed from the CLI\n')
  const { maintainer, contributor } = web

  await maintainer.page.goto(`${baseUrl}${repoPath}/requests`)
  const search = maintainer.page.getByRole('combobox', { name: 'Search requests, history and files' })
  await clickAfterHydration(maintainer.page.getByRole('button', { name: 'Search repository' }))
  await search.fill(name)
  await maintainer.page.getByRole('option', { name: new RegExp(name) }).click()
  await maintainer.page.waitForURL(`**${repoPath}/requests/${id}`)
  await maintainer.page.getByRole('heading', { name, exact: true }).waitFor()

  const question = `Why this file? (${runId})`
  await waitForClientHydration(maintainer.page.getByRole('textbox', { name: 'Start a new discussion' }))
  await maintainer.page.getByRole('textbox', { name: 'Start a new discussion' }).fill(question)
  await maintainer.page.getByRole('button', { name: 'Start discussion' }).click()
  await thread(maintainer.page, question).getByText(collaborators.maintainer.handle).waitFor()

  const answer = `It exercises the journey. (${runId})`
  await openRequest(contributor.page, id)
  const contributorThread = thread(contributor.page, question)
  await clickAfterHydration(contributorThread.getByRole('button', { name: 'Reply' }))
  await contributorThread.getByRole('textbox', { name: 'Reply' }).fill(answer)
  await contributorThread.getByRole('button', { name: 'Reply', exact: true }).last().click()
  await thread(contributor.page, answer).getByText(collaborators.contributor.handle).first().waitFor()
  const conversation = thread(maintainer.page, question)
  await conversation.getByText(answer).waitFor()
  const followUp = 'Thanks, that covers the case.'
  const quote = conversation.getByRole('button', { name: `Reply to ${collaborators.contributor.handle}` })
  await quote.click()
  const reply = conversation.getByRole('textbox', { name: 'Reply' })
  const draft = 'Thanks, that covers the test.'
  await reply.fill(draft)
  await quote.click()
  assert.ok(await reply.evaluate((input) => document.activeElement === input))
  await reply.press('Escape')
  await conversation.getByRole('button', { name: 'Cancel quoted reply' }).waitFor({ state: 'hidden' })
  await quote.click()
  assert.equal(await reply.inputValue(), draft)
  const interruptReply = (route) => serverFunctionName(route.request()).startsWith('createReply')
    ? route.abort()
    : route.fallback()
  await maintainer.page.route('**/_serverFn/**', interruptReply)
  try {
    await reply.press('Enter')
    await conversation.getByRole('alert').waitFor()
    await reply.waitFor()
    assert.ok(await reply.evaluate((input) => document.activeElement === input))
    assert.equal(await reply.inputValue(), draft)
    assert.equal(await conversation.getByText(draft).filter({ visible: true }).count(), 1)
  } finally {
    await maintainer.page.unroute('**/_serverFn/**', interruptReply)
  }
  await reply.fill(followUp)
  assert.equal(await conversation.getByText(draft).filter({ visible: true }).count(), 0)
  await reply.press('Enter')
  await thread(contributor.page, question).getByText(followUp).waitFor()
  assert.equal(await conversation.getByRole('button', { name: 'Retry reply' }).count(), 0)

  await maintainer.page.getByRole('button', { name: 'Revisions' }).click()
  await maintainer.page.getByRole('region', { name: 'Request changes' })
    .getByRole('link', { name: new RegExp(`latest ${head.slice(0, 12)}$`) }).click()
  await maintainer.page.getByText(path).first().waitFor()
  await maintainer.page.goBack()
  await clickAfterHydration(maintainer.page.getByRole('button', { name: 'Merge', exact: true }))
  await maintainer.page.getByRole('button', { name: 'Merge request' }).click()
  await waitForLifecycleBadge(maintainer.page, 'Merged')

  const { request } = await apiFetch(cli.maintainer.token, requestApi(id))
  assert.equal(request.state, 'Merged')
  assert.equal(request.merged_head_oid, head)
  const { discussions } = await apiFetch(cli.contributor.token, `${requestApi(id)}/timeline`)
  assert.deepEqual(
    discussions.map(({ author, body_markdown, latest_replies }) => ({
      author: author.handle,
      body: body_markdown,
      replies: latest_replies.map((reply) => [reply.author.handle, reply.body_markdown]),
    })),
    [{
      author: collaborators.maintainer.handle,
      body: question,
      replies: [[collaborators.contributor.handle, answer], [collaborators.maintainer.handle, followUp]],
    }],
  )
  const [first, second] = discussions[0].latest_replies
  assert.equal(second.reply_to?.id, first.id)
  for (const actor of [cli.maintainer, cli.contributor]) {
    await syncMain(actor)
    assert.equal(await readFile(join(actor.repo, path), 'utf8'), 'contributed from the CLI\n')
  }
  assert.match(request.merged_main_oid, /^[0-9a-f]{40}$/)
  const [remoteMain] = (await cli.maintainer.git('ls-remote', 'origin', 'refs/heads/main')).split(/\s+/)
  assert.match(remoteMain, /^[0-9a-f]{40}$/)
  assert.equal(await cli.maintainer.git('rev-parse', 'HEAD'), remoteMain)
  assert.equal(existsSync(join(cli.contributor.repo, 'internal/notes.md')), false)
})

test('a merge of a head that moved is refused and the page shows the new head', async () => {
  const name = `journey-stale-${runId}`
  const { id, head } = await submitRequest(name, `${name}.txt`, 'first revision\n')
  const { page } = web.maintainer
  await openRequest(page, id)
  const toggle = (expanded) => page.getByRole('button', { name: 'Revisions', exact: true, expanded })
  const revisions = page.getByRole('region', { name: 'Request changes' })
  async function openRevisions() {
    if (!await toggle(true).isVisible()) await clickAfterHydration(toggle(false))
    await toggle(true).waitFor()
    await revisions.waitFor()
  }
  async function closeRevisions() {
    await revisions.getByRole('searchbox', { name: 'Search revisions' }).press('Escape')
    await revisions.waitFor({ state: 'hidden' })
    await toggle(false).and(page.locator(':focus')).waitFor()
  }
  await openRevisions()
  const review = revisions.getByRole('button', { name: /^Mark reviewed/ })
  await page.evaluate(() => {
    const write = Storage.prototype.setItem
    Storage.prototype.setItem = function (key, value) {
      if (!key.startsWith('scope.review:')) return write.call(this, key, value)
      Storage.prototype.setItem = write
      throw new DOMException('Storage full', 'QuotaExceededError')
    }
  })
  await review.click()
  const warning = revisions.getByRole('alert')
  await warning.waitFor()
  await Promise.all([
    page.waitForResponse((response) => serverFunctionName(response.request()).startsWith('loadActivity')),
    cli.contributor.scope('request', 'edit', '--title', `${name} retitled`),
  ])
  await review.waitFor()
  assert.equal(await warning.count(), 1)
  await review.click()
  await revisions.getByRole('button', { name: 'Reviewed on this device' }).waitFor()
  assert.equal(await warning.count(), 0)
  await closeRevisions()
  const merge = page.getByRole('button', { name: 'Merge', exact: true })
  await clickAfterHydration(merge)
  const dialog = page.getByRole('form', { name: 'Merge this request?' })
  await dialog.getByText(`${head.slice(0, 12)} → main`).waitFor()

  async function pushWhileReviewing(content) {
    await writeFile(join(cli.contributor.repo, `${name}.txt`), content)
    await cli.contributor.commit('Revise while the maintainer reviews')
    const { request: { change: { head_oid: next } } } = await cli.contributor.scope('request', 'push')
    await dialog.getByRole('alert').filter({ hasText: `A new push arrived (${next.slice(0, 12)})` }).waitFor()
    assert.ok(await dialog.getByRole('button', { name: 'Merge request' }).isDisabled())
    await dialog.getByRole('button', { name: 'Cancel' }).click()
    return next
  }

  const newHead = await pushWhileReviewing('second revision\n')
  const updated = page.getByText('Updated since your review', { exact: true })
  await updated.waitFor()
  const viewport = page.viewportSize()
  await page.setViewportSize({ width: 375, height: 800 })
  await updated.waitFor()
  await openRevisions()
  await revisions.getByText('· Since your review').first().waitFor()
  const box = await revisions.boundingBox()
  const bounds = await page.getByRole('main').evaluate(node => ({ width: node.clientWidth, left: node.scrollLeft }))
  assert.equal(bounds.left, 0)
  assert.ok(box.x >= 0 && box.x + box.width <= bounds.width)
  assert.ok(box.y >= 0 && box.y + box.height <= 800)
  await closeRevisions()
  if (viewport) await page.setViewportSize(viewport)

  const bundle = await mkdtemp(join(workspace, 'presentation-'))
  await writeFile(join(bundle, 'index.html'), '<section><scope-title/><scope-feedback/></section>')
  await publishPresentation(cli.contributor, bundle)
  const options = page.getByRole('button', { name: 'More options', exact: true })
  await options.waitFor()
  await page.getByRole('button', { name: 'Ask for changes' }).click()
  await page.getByRole('textbox', { name: 'Start a new discussion' }).and(page.locator(':focus')).waitFor()
  await page.getByRole('button', { name: 'Close discussion' }).click()
  await options.click()
  await page.getByRole('button', { name: 'Standard view' }).waitFor()
  await page.keyboard.press('Escape')
  await merge.click()
  await dialog.getByText(`${newHead.slice(0, 12)} → main`).waitFor()
  const latest = await pushWhileReviewing('third revision\n')
  await options.waitFor({ state: 'detached' })
  const { request } = await apiFetch(cli.maintainer.token, requestApi(id))
  assert.equal(request.state, 'Open')
  assert.equal(request.change.head_oid, latest)
})

async function publishPresentation(actor, bundle) {
  const { response } = await actor.scope('request', 'presentation', 'show')
  await actor.scope('request', 'presentation', 'publish', bundle,
    '--expected-version', String(response.version), '--expected-revision', response.revision_id)
}

test('private presentation renders for a maintainer and stays hidden from a contributor', async t => {
  const owner = cli.owner
  await syncMain(owner)
  const name = `presentation-${runId}`
  const { request: { id } } = await owner.scope('request', 'start', name, '--view', 'private')
  t.after(async () => {
    await web.maintainer.page.emulateMedia({ colorScheme: null, reducedMotion: null })
    await owner.scope('request', 'close', '--request', id, '--yes')
  })
  await writeFile(join(owner.repo, `internal/${name}.txt`), 'private change\n')
  await owner.commit('Add private change')
  await owner.scope('request', 'push')
  let bundle = process.env.SCOPE_JOURNEY_PRESENTATION_DIR
  if (!bundle) {
    bundle = await mkdtemp(join(workspace, 'presentation-'))
    await writeFile(join(bundle, 'index.html'), '<scope-title/><scope-visual name="result"/>')
    await writeFile(join(bundle, 'result.html'), `<p>${name}</p>`)
  }
  await publishPresentation(owner, bundle)
  await owner.scope('request', 'submit', '--yes')
  const { presentation } = await apiFetch(cli.maintainer.token, `${requestApi(id)}/presentation`)
  const visuals = Object.keys(presentation.visuals)
  assert.ok(visuals.length, 'Supply an HTML presentation with at least one visual')
  const { page } = web.maintainer
  const button = label => page.getByRole('button', { name: label, exact: true })
  async function checkVisuals() {
    const errors = page.locator('.scope-visual').getByRole('alert')
    const controls = visuals.map(visual => button(`Enlarge ${visual}`))
    for (const control of controls) await control.or(errors).first().waitFor()
    await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))))
    assert.deepEqual(await errors.allTextContents(), [])
    for (const [index, visual] of visuals.entries()) {
      assert.ok(await controls[index].isVisible(), visual)
      assert.ok(await page.locator(`iframe[title="${visual}"]`).isVisible(), visual)
    }
    if (!process.env.SCOPE_JOURNEY_PRESENTATION_DIR) {
      await page.frameLocator('iframe[title="result"]').getByText(name, { exact: true }).waitFor()
    }
    await assertNoHorizontalOverflow(page)
  }
  await openRequest(page, id)
  await checkVisuals()
  await button('More options').press('Enter')
  await button('Standard view').press('Enter')
  await page.locator('.presentation').waitFor({ state: 'detached' })
  await page.getByRole('heading', { name, exact: true }).waitFor()
  await page.setViewportSize({ width: 390, height: 844 })
  await page.emulateMedia({ colorScheme: 'dark', reducedMotion: 'reduce' })
  await button('More options').press('Enter')
  await button('Author presentation').press('Enter')
  await checkVisuals()
  await openRequest(web.contributor.page, id)
  await web.contributor.page.getByText('Request not found', { exact: true }).waitFor()
  assert.equal(await web.contributor.page.locator('.presentation').count(), 0)
})

async function reviewPrivateMedia(page, requestId) {
  async function decodeImage(locator) {
    await locator.waitFor()
    return within(locator.evaluate(async image => {
      await image.decode()
      return image.currentSrc
    }), 30_000, `Failed to decode ${locator}`)
  }
  await clickAfterHydration(page.getByRole('button', { name: 'Expand photo retry-delivery.png' }))
  const imageUrl = await decodeImage(page.getByRole('img', { name: 'retry-delivery.png' }))
  await page.getByRole('button', { name: 'Close retry-delivery.png' }).click()

  const expandVideo = page.getByRole('button', { name: 'Expand video three-retries.mp4' })
  const posterUrl = await decodeImage(expandVideo.locator('img'))
  await expandVideo.click()
  const video = page.getByLabel('three-retries.mp4', { exact: true })
  await video.waitFor()
  const videoUrl = await within(video.evaluate(async player => {
    await player.play()
    await new Promise((resolve, reject) => {
      player.addEventListener('error', () => reject(new Error(player.error.message)), { once: true })
      function frame(_, { mediaTime }) {
        if (mediaTime > 0) resolve()
        else player.requestVideoFrameCallback(frame)
      }
      player.requestVideoFrameCallback(frame)
    })
    return player.currentSrc
  }), 30_000, 'Private video did not play a frame')
  await page.getByRole('button', { name: 'Close three-retries.mp4' }).click()

  for (const url of [imageUrl, posterUrl, videoUrl]) {
    assert.ok(url.startsWith(`${baseUrl}/api/media${repoPath}/${requestId}/`))
    const denied = await web.contributor.page.request.get(url, { maxRedirects: 0 })
    assert.equal(denied.status(), 404, 'A contributor must not be able to reuse a private media URL')
  }
}

test('signed-in private stack navigation preserves the pin across parent extension and hides names and media from a contributor', async () => {
  const actor = cli.owner
  await syncMain(actor)
  const parentName = `journey-stack-parent-${runId}`
  const childName = `journey-stack-child-${runId}`
  const parentTitle = `Private foundation ${runId}`
  const childTitle = `Private follow-up ${runId}`
  const parentPath = `internal/${parentName}.txt`
  const childPath = `internal/${childName}.txt`
  const parent = await actor.scope('request', 'start', parentName, '--view', 'private', '--title', parentTitle)
  const parentId = parent.request.id
  let childId
  const page = web.maintainer.page
  try {
    await writeFile(join(actor.repo, parentPath), 'private foundation\n')
    await actor.commit('Add private stack foundation')
    await actor.scope('request', 'push')
    await actor.scope('request', 'submit', '--yes')
    const child = await actor.scope('request', 'start', childName, '--base', parentId, '--title', childTitle)
    childId = child.request.id
    const pin = child.request.change.base
    await writeFile(join(actor.repo, childPath), 'private follow-up\n')
    await actor.commit('Add private stack follow-up')
    await actor.scope('request', 'push')
    const media = join(import.meta.dirname, '../../api/src/dev/seed/relay-media')
    await actor.scope('request', 'edit', '--attach', join(media, 'retry-delivery.png'),
      '--attach', join(media, 'three-retries.mp4'), '--wait')
    await actor.scope('request', 'submit', '--yes')

    await openRequest(page, childId)
    await reviewPrivateMedia(page, childId)
    const dependency = page.getByRole('navigation', { name: 'Merge order' })
    const parentLink = dependency.getByRole('link', { name: parentTitle, exact: true })
    const stackToggle = page.getByRole('button', { name: 'Merge order', exact: true })
    const checkPin = async (head) => {
      await page.getByRole('button', { name: 'Details', exact: true }).click()
      const details = page.getByRole('region', { name: 'Request details' })
      await details.getByText('Git and checkout', { exact: true }).click()
      await details.getByText('Review base', { exact: true }).locator('..').getByText(pin.head_oid.slice(0, 12)).waitFor()
      await details.getByText('Base now', { exact: true }).locator('..').getByText(head.slice(0, 12)).waitFor()
      await page.keyboard.press('Escape')
    }
    const returnToChild = async () => {
      await page.waitForURL(`**${repoPath}/requests/${parentId}?stack=true`)
      await dependency.getByRole('link', { name: childTitle, exact: true }).click()
      await page.waitForURL(`**${repoPath}/requests/${childId}?stack=true`)
    }
    await waitForClientHydration(stackToggle)
    await page.keyboard.press('[')
    const queue = page.getByRole('complementary', { name: 'Requests workspace' })
    const selected = queue.locator('[aria-current="page"]')
    await selected.filter({ hasText: childTitle }).waitFor()
    await clickAfterHydration(stackToggle)
    await parentLink.waitFor()
    await selected.filter({ hasText: childTitle }).waitFor()
    await clickAfterHydration(stackToggle)
    await dependency.waitFor({ state: 'hidden' })
    await clickAfterHydration(stackToggle)
    await parentLink.waitFor()
    await checkPin(pin.head_oid)
    await actor.git('switch', parentName)
    await writeFile(join(actor.repo, parentPath), 'private foundation extended\n')
    await actor.commit('Extend private stack foundation')
    const extended = await actor.scope('request', 'push')
    await page.getByText('Earlier request updated', { exact: true }).waitFor()
    await checkPin(extended.request.change.head_oid)
    await clickAfterHydration(parentLink)
    await returnToChild()
    const primary = page.getByRole('navigation', { name: 'Primary' })
    await page.getByRole('button', { name: 'Repository tools' }).click()
    await page.getByRole('dialog', { name: 'Repository tools' }).getByRole('link', { name: 'Runs', exact: true }).click()
    await page.getByRole('heading', { name: 'Runs', exact: true }).waitFor()
    await primary.getByRole('link', { name: 'Requests', exact: true }).click()
    await page.waitForURL(`**${repoPath}/requests/${childId}?stack=true`)
    await page.getByText('Earlier request updated', { exact: true }).waitFor()
    await checkPin(extended.request.change.head_oid)

    await page.setViewportSize({ width: 390, height: 844 })
    await clickAfterHydration(parentLink)
    await returnToChild()
    await dependency.locator('[aria-current="page"]').filter({ hasText: childTitle }).waitFor()
    await assertNoHorizontalOverflow(page)

    const contributor = web.contributor.page
    for (const id of [parentId, childId]) {
      await openRequest(contributor, id)
      await contributor.getByText('Request not found', { exact: true }).waitFor()
      assert.equal(await contributor.getByText(parentTitle, { exact: true }).count(), 0)
      assert.equal(await contributor.getByText(childTitle, { exact: true }).count(), 0)
      assert.equal(await contributor.getByRole('navigation', { name: 'Merge order' }).count(), 0)
    }
    await contributor.goto(`${baseUrl}${repoPath}/requests`)
    const search = contributor.getByRole('combobox', { name: 'Search requests, history and files' })
    await clickAfterHydration(contributor.getByRole('button', { name: 'Search repository' }))
    await search.fill(`journey-stack`)
    await contributor.getByText('No matches.', { exact: true }).waitFor()
    assert.equal(await contributor.getByText(parentTitle, { exact: true }).count(), 0)
    assert.equal(await contributor.getByText(childTitle, { exact: true }).count(), 0)
  } finally {
    await page.setViewportSize({ width: 1280, height: 900 })
    if (childId) await actor.scope('request', 'close', '--request', childId, '--yes')
    await actor.scope('request', 'close', '--request', parentId, '--yes')
  }
})

test('a four-deep stack continues to the next request and lets the reviewer choose at a fork', async () => {
  const actor = cli.maintainer
  const { page } = web.maintainer
  const created = []
  async function layer(label, base) {
    const name = `journey-${label}-${runId}`
    const args = base ? ['--base', base.id] : ['--view', 'private']
    const { request } = await actor.scope('request', 'start', name, ...args, '--title', name)
    created.push(request.id)
    await writeFile(join(actor.repo, 'internal', `${name}.txt`), `${label}\n`)
    await actor.commit(name)
    await actor.scope('request', 'push')
    await actor.scope('request', 'submit', '--yes')
    return request
  }
  const url = (request) => `${baseUrl}${repoPath}/requests/${request.id}?view=private`
  const order = page.getByRole('navigation', { name: 'Merge order' })
  const merge = async (...following) => {
    await clickAfterHydration(page.getByRole('button', { name: 'Merge', exact: true }))
    const dialog = page.getByRole('form', { name: 'Merge this request?' })
    for (const request of following) await dialog.getByText(request.title, { exact: false }).waitFor()
    await dialog.getByRole('button', { name: 'Merge request' }).click()
  }

  await syncMain(actor)
  try {
    const root = await layer('foundation')
    const fork = await layer('shared', root)
    const left = await layer('left', fork)
    const tip = await layer('tip', left)
    const right = await layer('right', fork)
    await page.goto(url(tip))
    const toggle = page.getByRole('button', { name: 'Merge order', exact: true })
    await clickAfterHydration(page.getByRole('link', { name: /^Changes:/ }))
    await page.waitForURL(`${baseUrl}${repoPath}/requests/${tip.id}/changes?view=private`)
    await page.getByRole('navigation', { name: 'Request changes navigation' }).getByRole('link', { name: 'Discussion' }).click()
    await page.waitForURL(url(tip))
    await clickAfterHydration(toggle)
    await order.getByRole('link', { name: right.title }).waitFor()
    const titles = await order.getByRole('link').allTextContents()
    assert.deepEqual(titles.slice(0, 2), [root.title, fork.title])
    assert.deepEqual(titles.slice(2).sort(), [left.title, right.title])
    const selected = order.locator('[aria-current="page"]').filter({ hasText: tip.title })
    await selected.waitFor()
    await toggle.click()
    await order.waitFor({ state: 'hidden' })
    await page.setViewportSize({ width: 320, height: 568 })
    await toggle.click()
    const assertVisible = async () => {
      await selected.waitFor()
      const visible = await selected.evaluate((row) => new Promise((resolve) => {
        const observer = new IntersectionObserver(([entry]) => {
          observer.disconnect()
          resolve(entry.intersectionRatio)
        })
        requestAnimationFrame(() => observer.observe(row))
      }))
      assert.ok(visible > 0.99, 'Opening the stack should reveal the entire selected request')
    }
    await assertVisible()
    await page.reload()
    await assertVisible()
    await assertNoHorizontalOverflow(page)
    await page.setViewportSize({ width: 1280, height: 900 })
    await order.getByRole('link', { name: root.title }).click()
    await page.waitForURL(url(root) + '&stack=true')
    assert.doesNotMatch(await order.innerText(), /Stack \d+ of \d+/i)
    await order.getByRole('link', { name: fork.title }).waitFor()
    await merge(fork)
    await page.waitForURL(url(fork))
    await toggle.click()
    await order.getByRole('link', { name: left.title }).waitFor()
    await order.getByRole('link', { name: right.title }).waitFor()
    const continued = await apiFetch(actor.token, requestApi(fork.id))
    assert.equal(continued.request.state, 'Open')
    assert.equal(continued.claimer, null)
    await merge(left, right)
    const choices = page.getByRole('region', { name: 'Request merged' })
    await choices.getByRole('link', { name: left.title }).waitFor()
    assert.equal(page.url(), url(fork) + '&stack=true')
    await choices.getByRole('link', { name: right.title }).click()
    await page.waitForURL(url(right) + '&stack=true')
    const detail = await apiFetch(actor.token, requestApi(right.id))
    assert.equal(detail.request.state, 'Open')
    assert.equal(detail.claimer, null)
  } finally {
    for (const id of created.reverse()) {
      const { request } = await apiFetch(actor.token, requestApi(id))
      if (request.state !== 'Merged') await actor.scope('request', 'close', '--request', id, '--yes')
    }
    await syncMain(actor)
  }
})

test('Clerk sign-in returns a collaborator to the account settings they requested', async () => {
  const session = await signInThroughForm(browser, collaborators.contributor, '/settings')
  try {
    await session.page.waitForURL(`${baseUrl}/settings`)
    await session.page.getByText(`@${collaborators.contributor.handle}`, { exact: true }).first().waitFor()
    assert.deepEqual(session.pageErrors, [])
  } finally {
    await closeSession(session)
  }
})

test('a lapsed sign-in is renewed when a request is opened', async () => {
  const { page } = web.maintainer
  await page.goto(`${baseUrl}${repoPath}/requests`)
  const request = page.locator('main a[href*="/requests/req_"]').first()
  await waitForClientHydration(request)
  const [title] = (await request.innerText()).split('\n')
  await page.context().clearCookies({ name: /^__session/ })
  await request.click()
  await page.getByRole('heading', { level: 1, name: title, exact: true }).waitFor()
})

test('starting work keeps one selected queue row while other viewers still see the ask', async () => {
  const { page } = web.maintainer
  const title = 'Login times out after 30 seconds on slow connections'
  const filterAsk = async (viewer) => {
    await openRequest(viewer, 'req_demo_asked')
    await clickAfterHydration(viewer.getByRole('button', { name: 'Show sidebar', exact: true }))
    const sidebar = viewer.getByRole('complementary', { name: 'Requests workspace' })
    const filter = sidebar.getByRole('searchbox', { name: 'Search requests' })
    await waitForClientHydration(filter)
    await filter.fill(title)
    await sidebar.getByRole('heading', { name: /^Asks 1$/ }).waitFor()
    return sidebar
  }
  const sidebar = await filterAsk(page)
  const start = page.getByRole('button', { name: 'I’ll make the change' })
  await start.click()
  const release = page.getByRole('button', { name: 'Release', exact: true })
  await release.waitFor()
  try {
    await sidebar.getByRole('heading', { name: /^Needs you 1$/ }).waitFor()
    const selected = sidebar.getByRole('link', { name: new RegExp(title) })
    assert.equal(await selected.count(), 1)
    assert.equal(await selected.getAttribute('aria-current'), 'page')
    assert.equal(await sidebar.getByRole('heading', { name: /^Asks/ }).count(), 0)
    await sidebar.getByRole('button', { name: 'Collapse requests sidebar' }).click()
    await sidebar.evaluate((element) => Promise.all(element.closest('[data-collapsed]').getAnimations().map((a) => a.finished)))
    await page.keyboard.press('j')
    assert.ok(await selected.evaluate((link) => {
      const row = link.closest('article').getBoundingClientRect()
      const rail = link.closest('aside').getBoundingClientRect()
      return link.matches(':focus-visible') && row.left >= rail.left && row.right <= rail.right
    }), 'The focused request must fit inside the collapsed sidebar')
    await page.keyboard.press('s')
    const snooze = sidebar.getByRole('menu', { name: 'Snooze request req_demo_asked' })
    await snooze.locator('[role="menuitem"]:focus-visible').waitFor()
    await page.keyboard.press('Escape')
    await snooze.waitFor({ state: 'hidden' })
    assert.ok(await selected.evaluate((link) => link.matches(':focus-visible')))
    await page.keyboard.press('[')
    await page.setViewportSize({ width: 320, height: 640 })
    await page.getByRole('navigation', { name: 'Request navigation' }).getByRole('link', { name: 'Requests' }).click()
    await sidebar.getByRole('button', { name: `Actions for ${title}` }).click()
    const actions = sidebar.getByRole('button', { name: 'Set aside request req_demo_asked', exact: true })
    await actions.waitFor()
    const link = await selected.boundingBox()
    const action = await actions.boundingBox()
    const list = await sidebar.locator('.request-workspace-scroll').boundingBox()
    assert.ok(action.y > link.y + link.height, 'Touch actions must clear the title')
    assert.ok(action.y + action.height <= list.y + list.height, 'Touch actions must clear the footer')
    await selected.click()
    const other = await filterAsk(web.contributor.page)
    await other.getByRole('link', { name: new RegExp(`${collaborators.maintainer.handle} is making the change`) }).waitFor()
  } finally {
    await release.click()
    await start.waitFor()
  }
})

test('the first push from a web draft publishes its branch for checkout', async () => {
  const { page } = web.contributor
  const actor = cli.contributor
  const branch = `draft-${runId}`
  await syncMain(actor)
  await page.goto(`${baseUrl}${repoPath}/requests`)
  await clickAfterHydration(page.getByRole('button', { name: 'New draft' }))
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Title').fill('Document the public example')
  await dialog.getByLabel('Branch name').fill(branch)
  await dialog.getByRole('button', { name: 'Create draft' }).click()
  await page.getByRole('heading', { name: 'Document the public example', exact: true }).waitFor()
  const id = new URL(page.url()).pathname.split('/').at(-1)
  try {
    await page.getByRole('button', { name: 'Edit description' }).click()
    const description = page.getByRole('textbox', { name: 'Request description' })
    await description.fill('Add the example.')
    await page.getByRole('heading', { name: 'Document the public example', exact: true }).click()
    await page.keyboard.press('[')
    const search = page.getByRole('searchbox', { name: 'Search requests', exact: true })
    await search.fill('no-match-' + runId)
    await page.getByText('No matching requests.').waitFor()
    await page.getByRole('button', { name: 'Collapse requests sidebar' }).click()
    await page.keyboard.press('/')
    await search.waitFor()
    await search.clear()
    assert.equal(await description.inputValue(), 'Add the example.')
    await page.getByRole('button', { name: '+ What I tested' }).click()
    await page.keyboard.insertText('Clean checkout')
    await page.getByRole('button', { name: '+ Not tested' }).click()
    await page.keyboard.insertText('Windows')
    assert.equal(await description.inputValue(), 'Add the example.\n\n## What I tested\n\nClean checkout\n\n## Not tested\n\nWindows')
    await page.getByRole('button', { name: 'Save', exact: true }).click()
    await page.getByText('Clean checkout', { exact: true }).waitFor()
    await page.getByText('Windows', { exact: true }).waitFor()
    await page.getByRole('button', { name: 'First push' }).click()
    const firstPush = page.getByRole('region', { name: 'Push your first changes' })
    assert.deepEqual(await firstPush.locator('pre code').allTextContents(), [
      `git switch -c ${branch} main`, `scope request push --request ${id}`,
    ])
    await actor.git('switch', '-c', branch, 'main')
    await writeFile(join(actor.repo, `${branch}.md`), 'Public example\n')
    await actor.commit('Document the public example')
    await actor.scope('request', 'push', '--request', id)
    await openRequest(page, id)
    await clickAfterHydration(page.getByRole('button', { name: 'New revision' }))
    await page.getByRole('region', { name: 'Push a new revision' }).getByText(`scope request checkout --request ${id}`, { exact: true }).waitFor()
    await actor.scope('request', 'checkout', '--request', id)
  } finally {
    await actor.scope('request', 'close', '--request', id, '--yes')
    await syncMain(actor)
  }
})

test('a saved idea remains in Requests after a reload and opens as an ask', async () => {
  const { page } = web.maintainer
  const title = `Keep **sample** orders for QA ${runId}`
  await page.goto(`${baseUrl}${repoPath}/requests`)
  const input = page.getByRole('textbox', { name: 'New idea' })
  await waitForClientHydration(input)
  await input.fill(title)
  await page.getByRole('button', { name: 'Show sidebar' }).click()
  await page.getByRole('button', { name: 'Hide sidebar' }).click()
  assert.equal(await input.inputValue(), title)
  await page.getByRole('button', { name: 'Viewing as' }).click()
  await page.getByRole('menuitemradio', { name: 'Public', exact: true }).click()
  await page.getByRole('button', { name: 'Viewing as Public' }).waitFor()
  assert.equal(await input.inputValue(), title)
  await page.getByRole('button', { name: 'Save idea' }).click()
  const idea = page.getByRole('link').filter({ hasText: title })
  await idea.waitFor()
  await page.reload()
  await idea.click()
  await page.getByRole('heading', { name: title, exact: true }).waitFor()
  const { request } = await apiFetch(cli.maintainer.token, requestApi(new URL(page.url()).pathname.split('/').at(-1)))
  assert.equal(request.state, 'Asked')
  assert.equal(request.title, title)
})

test('a visibility approval preserves a concurrent draft and blocks an outdated approval', async () => {
  await reviewVisibility(web.maintainer.page, repoPath, runId)
})
