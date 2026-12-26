export const VIEWER_CHANGED_EVENT = 'scope-viewer-changed'

export const pagePersonScript = `(function () {
  var shownFor = person()
  var leftBy = null
  var notice = null

  function person() {
    var times = document.cookie.split('; ')
      .filter(function (cookie) { return cookie.startsWith('__client_uat') && !cookie.endsWith('=0') })
      .map(function (cookie) { return cookie.slice(cookie.indexOf('=') + 1) })
    return Array.from(new Set(times)).sort().join()
  }

  function askAgain() {
    setTimeout(offerReload, 5000)
    leftBy = null
    document.body.hidden = true
    Object.defineProperty(document, 'cookie', { configurable: true, get: function () { return '' }, set: function () {} })
    stop()
    location.reload()
  }

  function offerReload() {
    if (notice) return
    notice = document.createElement('dialog')
    var message = document.createElement('h1')
    var button = document.createElement('button')
    notice.className = 'm-auto flex flex-col items-center gap-4 bg-transparent p-4 text-foreground backdrop:bg-background'
    notice.ariaLabel = 'This page needs to reload'
    notice.addEventListener('close', function () { notice.showModal() })
    message.className = 'text-center text-lg font-semibold'
    message.textContent = notice.ariaLabel
    button.className = 'rounded-md border px-4 py-2 text-sm font-medium'
    button.textContent = 'Reload'
    button.addEventListener('click', function () { location.reload() })
    notice.append(message, button)
    document.documentElement.append(notice)
    notice.showModal()
  }

  function wake(event) {
    var awake = event.type === 'pageshow' || document.visibilityState === 'visible'
    if (leftBy !== null && awake && (person() !== shownFor || person() !== leftBy)) askAgain()
  }

  addEventListener('${VIEWER_CHANGED_EVENT}', function () { shownFor = person() })
  addEventListener('pagehide', function () { leftBy = person() })
  ;['focus', 'visibilitychange', 'pageshow'].forEach(function (name) { addEventListener(name, wake, true) })
  addEventListener('pageshow', function () { leftBy = null })
})()`
