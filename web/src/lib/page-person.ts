export const VIEWER_CHANGED_EVENT = 'scope-viewer-changed'

export const pagePersonScript = `(function () {
  var nonce = document.currentScript.nonce
  var note = (history.state || {}).scopeAskedAfter
  var reloaded = (performance.getEntriesByType('navigation')[0] || {}).type === 'reload'
  var askedAfter = reloaded && note
  var shownFor = person()
  var leftBy = null
  var notice = null

  function person() {
    var times = document.cookie.split('; ')
      .filter(function (cookie) { return cookie.startsWith('__client_uat') && !cookie.endsWith('=0') })
      .map(function (cookie) { return cookie.slice(cookie.indexOf('=') + 1) })
    return Array.from(new Set(times)).sort().join()
  }

  function remember(asked) {
    history.replaceState(Object.assign({}, history.state, { scopeAskedAfter: asked }), '')
  }

  function hide() {
    leftBy = null
    document.body.hidden = true
    Object.defineProperty(document, 'cookie', { configurable: true, get: function () { return '' }, set: function () {} })
    stop()
  }

  function askAgain() {
    setTimeout(offerReload, 5000)
    hide()
    remember(nonce)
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

  function onceShown(check) {
    if (document.prerendering) document.addEventListener('prerenderingchange', check, { once: true })
    else check()
  }

  function drawnFor(owner) {
    onceShown(function () {
      if (owner === person()) return
      if (!askedAfter) askAgain()
      else if (askedAfter === nonce || !navigator.onLine) {
        hide()
        offerReload()
      }
    })
  }

  function drawnOnce() {
    onceShown(function () {
      var drawnBefore = false
      try {
        drawnBefore = sessionStorage.getItem('scope-drawn-' + nonce) !== null
        sessionStorage.setItem('scope-drawn-' + nonce, '1')
      } catch {}
      if (!askedAfter && drawnBefore) askAgain()
    })
  }

  function wake(event) {
    var awake = event.type === 'pageshow' || document.visibilityState === 'visible'
    if (leftBy !== null && awake && (person() !== shownFor || person() !== leftBy)) askAgain()
  }

  if (note) remember(undefined)
  window.scopeDrawnFor = drawnFor
  window.scopeDrawnOnce = drawnOnce
  addEventListener('${VIEWER_CHANGED_EVENT}', function () { shownFor = person() })
  addEventListener('pagehide', function () { leftBy = person() })
  ;['focus', 'visibilitychange', 'pageshow'].forEach(function (name) { addEventListener(name, wake, true) })
  addEventListener('pageshow', function () { leftBy = null })
})()`
