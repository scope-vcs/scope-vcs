import { test } from 'node:test'
import { requestRepoPath, withPage } from './browser-smoke.mjs'
import { serverFunctionName } from './server-functions-smoke.mjs'

const WORKER = `
  self.onmessage = ({ data }) => {
    if (!data.source.includes('This one never ends')) self.postMessage({ attachments: [], kind: 'drawn', parts: [{ html: '<p>Formatted by the worker</p>' }] })
  }
  self.postMessage('ready')
`

test('a slow text someone left does not hold up the next one they open', async () => {
  await withPage(`${requestRepoPath}/requests`, async (page) => {
    const open = (id) => page.locator(`a[href$="/requests/${id}"]:visible`).first().click()
    await open('req_demo_ready')
    await page.getByText('This one never ends').first().waitFor()
    await open('req_demo_asked')
    await page.getByText('Formatted by the worker').waitFor({ timeout: 8_000 })
  }, { prepare: async (page) => {
    await page.route('**/draw-markdown.worker*', (route) => route.fulfill({ body: WORKER, contentType: 'text/javascript' }))
    await page.route('**/_serverFn/**', async (route) => {
      if (!serverFunctionName(route.request()).startsWith('loadRequestState_')) return route.continue()
      const response = await route.fetch()
      return route.fulfill({ response, body: lengthenDescription(await response.text()) })
    })
  } })
})

function lengthenDescription(body) {
  const words = '[word] '.repeat(500)
  return body
    .replace('This request adds bounded retry timing to the remote client.', `This one never ends. ${words}`)
    .replace('The same happens on a tethered phone connection', `This one ends. ${words}`)
}
