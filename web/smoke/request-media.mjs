import assert from 'node:assert/strict'
import { within } from './within.mjs'

const MiB = 1024 * 1024

function videoRange(header = 'bytes=0-', size) {
  const match = /^bytes=(\d+)-(\d*)$/.exec(header)
  assert(match, 'Unsupported video byte range')
  const start = Number(match[1])
  const end = Math.min(match[2] ? Number(match[2]) : size - 1, size - 1, start + MiB - 1)
  assert(start <= end, 'Invalid video byte range')
  return {
    range: `bytes=${start}-${end}`,
    contentRange: `bytes ${start}-${end}/${size}`,
    length: end - start + 1,
  }
}

async function mediaBody(response, derivative, part) {
  const length = part?.length ?? derivative.size_bytes
  assert.equal(response.status, part ? 206 : 200)
  assert.equal(response.headers.get('content-type'), derivative.media_type)
  if (part) assert.equal(response.headers.get('content-range'), part.contentRange)
  const body = Buffer.alloc(length)
  let offset = 0
  for await (const chunk of response.body) {
    assert(offset + chunk.length <= length, 'Media exceeds the requested byte count')
    body.set(chunk, offset)
    offset += chunk.length
  }
  assert.equal(offset, length, 'Truncated media response')
  return body
}

export async function verifyMedia(page, path, derivative, read) {
  const video = derivative.kind === 'VideoPlayback'
  const size = derivative.size_bytes
  assert(Number.isSafeInteger(size) && size > 0, 'Invalid media size')
  assert(video || size <= 32 * MiB, 'Preview exceeds the 32 MiB verification limit')
  const url = 'https://media.invalid' + path
  let requests = 0
  let failure
  await page.route(url, async route => {
    try {
      assert(++requests <= (video ? 16 : 1), 'Media verification request limit exceeded')
      const part = video ? videoRange(route.request().headers().range, size) : null
      const response = await read(part?.range)
      const body = await mediaBody(response, derivative, part).catch(async error => {
        if (!response.bodyUsed) await response.body?.cancel()
        throw error
      })
      const headers = { 'content-type': derivative.media_type }
      if (part) {
        headers['accept-ranges'] = 'bytes'
        headers['content-range'] = part.contentRange
      }
      await route.fulfill({ status: response.status, headers, body })
    } catch (error) {
      failure ??= error
      await route.abort().catch(() => {})
    }
  })
  try {
    await page.setContent(video ? '<video muted playsinline></video>' : '<img>')
    const decoded = page.locator('video, img').evaluate(async (element, src) => {
      element.src = src
      if (element instanceof HTMLImageElement) return element.decode()
      const frame = new Promise((resolve, reject) => {
        element.onerror = () => reject(new Error(`Playback failed (${element.error?.code}) ${element.error?.message}`))
        element.requestVideoFrameCallback(resolve)
      })
      await Promise.all([element.play(), frame])
    }, url)
    await within(decoded, 30_000, 'Timed out decoding media')
  } catch (error) {
    failure ??= error
  } finally {
    if (video) {
      await page.evaluate(() => {
        const video = document.querySelector('video')
        video?.removeAttribute('src')
        video?.load()
      }).catch(error => { failure ??= error })
    }
    await page.unrouteAll({ behavior: 'wait' })
  }
  if (failure) throw new Error(`Failed to decode ${derivative.kind} at ${path}`, { cause: failure })
}
