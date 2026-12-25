export const VIEWER_CHANGED_EVENT = 'scope-viewer-changed'

export const pagePersonScript = `(function () {
  var nonce = document.currentScript.nonce
  var askedAfter = (history.state || {}).scopeAskedAfter
  var shownFor = person()
  var leftBy = null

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
    Object.defineProperty(document, 'cookie', { get: function () { return '' }, set: function () {} })
    document.body.hidden = true
    stop()
  }

  function askAgain() {
    hide()
    remember(nonce)
    location.reload()
    setTimeout(offerReload, 5000)
  }

  function offerReload() {
    var notice = document.createElement('div')
    var message = document.createElement('h1')
    var button = document.createElement('button')
    notice.className = 'flex min-h-screen flex-col items-center justify-center gap-4 bg-background p-4 text-foreground'
    message.className = 'text-center text-lg font-semibold'
    message.textContent = 'This page needs to reload'
    button.className = 'rounded-md border px-4 py-2 text-sm font-medium'
    button.textContent = 'Reload'
    button.addEventListener('click', function () { location.reload() })
    notice.append(message, button)
    document.documentElement.append(notice)
    button.focus()
  }

  function drawnFor(owner) {
    if (document.prerendering) return document.addEventListener('prerenderingchange', function () { drawnFor(owner) }, { once: true })
    var someoneElse = owner !== person()
    var drawnBefore = false
    try {
      drawnBefore = sessionStorage.getItem('scope-drawn-' + nonce) !== null
      sessionStorage.setItem('scope-drawn-' + nonce, '1')
    } catch {}
    if (askedAfter === nonce && someoneElse) {
      hide()
      offerReload()
    } else if (!askedAfter && (someoneElse || drawnBefore)) askAgain()
  }

  function wake(event) {
    var awake = event.type === 'pageshow' || document.visibilityState === 'visible'
    if (leftBy !== null && awake && (person() !== shownFor || person() !== leftBy)) askAgain()
  }

  if (askedAfter) remember(undefined)
  window.scopeDrawnFor = drawnFor
  addEventListener('${VIEWER_CHANGED_EVENT}', function () { shownFor = person() })
  addEventListener('pagehide', function () { leftBy = person() })
  ;['focus', 'visibilitychange', 'pageshow'].forEach(function (name) { addEventListener(name, wake, true) })
  addEventListener('pageshow', function () { leftBy = null })
})()`
