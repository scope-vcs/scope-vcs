const BUSY = Symbol.for('scope.web.clerk-key-refresh-busy')
const exitCheckMs = 1_000

type ClerkKeyRefreshRegistry = { [BUSY]?: boolean }

export function setClerkKeyRefreshBusy(busy: boolean) {
  ;(globalThis as ClerkKeyRefreshRegistry)[BUSY] = busy
}

export function exitDespiteClerkKeyRefresh() {
  setInterval(() => {
    if ((globalThis as ClerkKeyRefreshRegistry)[BUSY]) process.exit()
  }, exitCheckMs).unref()
}
