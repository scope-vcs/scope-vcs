const NEVER_IDLE_PAGE_WAIT_MS = 100
const NO_IDLE_CALLBACK_WAIT_MS = 32

export function layOutSkippedWhenIdle(blocks: readonly HTMLElement[]) {
  const lastBlockForSafariSelectAll = blocks.slice(-1)
  const waiting = [...blocks.slice(0, -1).reverse(), ...lastBlockForSafariSelectAll]
  let stopped = false
  const showNext = () => {
    const block = stopped ? undefined : waiting.pop()
    if (!block) return
    block.style.contentVisibility = 'visible'
    whenIdle(showNext)
  }
  whenIdle(showNext)
  return () => { stopped = true }
}

function whenIdle(task: () => void) {
  if (typeof window.requestIdleCallback === 'function') window.requestIdleCallback(task, { timeout: NEVER_IDLE_PAGE_WAIT_MS })
  else window.setTimeout(task, NO_IDLE_CALLBACK_WAIT_MS)
}
