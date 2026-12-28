const LONGEST_WARM_START_MS = 10_000
const PUBLIC_PROJECT = '/adamblumoff/scope-vcs'
const FIRST_PAGES = ['/', PUBLIC_PROJECT, `${PUBLIC_PROJECT}/code?file=web%2Fpackage.json`]

export async function warmStart(
  answer: (request: Request) => Promise<Response>,
  longestMs = LONGEST_WARM_START_MS,
) {
  const signal = AbortSignal.timeout(longestMs)
  const outOfTime = new Promise<void>((resolve) => {
    signal.addEventListener('abort', () => resolve(), { once: true })
  })
  await Promise.race([openFirstPages(answer, signal), outOfTime])
}

async function openFirstPages(answer: (request: Request) => Promise<Response>, signal: AbortSignal) {
  for (const path of FIRST_PAGES) {
    if (signal.aborted) return
    try {
      const response = await answer(new Request(`http://localhost${path}`, { signal }))
      await response.arrayBuffer()
    } catch {}
  }
}
