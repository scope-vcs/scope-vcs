import assert from 'node:assert/strict'
import { test } from 'node:test'
import { withPage } from './browser-smoke.mjs'

const viewport = { width: 320, height: 240 }
const TIME_TO_REST_MS = 9_000

function countDraws() {
  globalThis.__draws = 0
  WebGL2RenderingContext.prototype.drawElements = () => { globalThis.__draws++ }
  WebGL2RenderingContext.prototype.drawArrays = () => { globalThis.__draws++ }
}

test('the marketing scene stops drawing at rest and draws again when the pointer moves or its context returns', async () => {
  await withPage('/', async (page) => {
    await page.locator('.opening[data-ready]').waitFor()
    const drawsDuring = async (milliseconds) => {
      const before = await page.evaluate(() => globalThis.__draws)
      await page.clock.runFor(milliseconds)
      return await page.evaluate(() => globalThis.__draws) - before
    }

    assert(await drawsDuring(TIME_TO_REST_MS) > 0, 'the scene never drew')
    assert.equal(await drawsDuring(1_000), 0, 'the scene kept drawing with nobody interacting')

    await page.mouse.move(200, 120)
    assert(await drawsDuring(100) > 0, 'the scene ignored the pointer after resting')
    await drawsDuring(TIME_TO_REST_MS)
    assert.equal(await drawsDuring(1_000), 0, 'the scene did not rest again')

    for (const [action, event] of [['loseContext', 'webglcontextlost'], ['restoreContext', 'webglcontextrestored']]) {
      await page.evaluate(([action, event]) => new Promise((resolve) => {
        const canvas = document.querySelector('.opening-stage > canvas')
        globalThis.__context ??= canvas.getContext('webgl2').getExtension('WEBGL_lose_context')
        canvas.addEventListener(event, () => resolve(), { once: true })
        globalThis.__context[action]()
      }), [action, event])
    }
    assert(await drawsDuring(100) > 0, 'the scene stayed blank after its context returned')
  }, {
    prepare: async (page) => {
      await page.clock.install()
      await page.addInitScript(countDraws)
    },
    viewport,
  })
})
