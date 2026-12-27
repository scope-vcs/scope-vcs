const RELOADED_KEY = 'scope-reloaded-for:'
const ROUTER_RELOADS_ONCE_PER_MESSAGE = 'Failed to fetch dynamically imported module'

export const OFFLINE_PAGE_MESSAGE = 'You’re offline. This page opens when you’re back online.'

export const recoverLostFiles = `(function () {
  var styleAskedAgain = {}
  var scriptAskedAgain = false

  function arrived(url, cache, wait) {
    return fetch(url, { cache: cache })
      .then(function (response) { return response.blob().then(function () { return response.ok }) })
      .catch(function () {
        return new Promise(function (resolve) { setTimeout(resolve, wait) })
          .then(function () { return arrived(url, cache, Math.min(wait * 2, 5000)) })
      })
  }

  function askAgain(lost) {
    var copy = document.createElement(lost.localName)
    Array.from(lost.attributes, function (attribute) { copy.setAttribute(attribute.name, attribute.value) })
    copy.nonce = lost.nonce
    lost.replaceWith(copy)
  }

  function hasRules(style) {
    try { return style.sheet.cssRules.length > 0 } catch { return false }
  }

  function recoverStyle(style) {
    if (styleAskedAgain[style.href]) return
    styleAskedAgain[style.href] = true
    arrived(style.href, 'default', 500).then(function (found) { if (found) askAgain(style) })
  }

  function recoverScript(script) {
    var cache = scriptAskedAgain ? 'reload' : 'default'
    arrived(script.src, cache, 500).then(function (found) {
      return Promise.all(Array.from(document.querySelectorAll('link[rel=modulepreload]'), function (link) {
        return link.href === script.src ? found : arrived(link.href, cache, 500)
      }))
    }).then(function (found) {
      if (scriptAskedAgain) return reloadOnce(script)
      scriptAskedAgain = true
      if (found.every(Boolean)) askAgain(script)
      else recoverScript(script)
    })
  }

  function reloadOnce(script) {
    try {
      var key = '${RELOADED_KEY}' + script.src
      if (sessionStorage.getItem(key)) return
      sessionStorage.setItem(key, '1')
      location.reload()
    } catch {}
  }

  document.querySelectorAll('link[rel=stylesheet]').forEach(function (style) {
    if (!hasRules(style)) recoverStyle(style)
  })
  addEventListener('error', function (event) {
    var lost = event.target
    if (lost.localName === 'link' && lost.rel === 'stylesheet') recoverStyle(lost)
    if (lost.localName === 'script' && lost.type === 'module') recoverScript(lost)
  }, true)
})();`

export function reloadOncePerBuildForMissingAssets() {
  window.addEventListener('vite:preloadError', ({ payload }) => {
    const runningBuild = import.meta.url
    payload.message = navigator.onLine ? `${ROUTER_RELOADS_ONCE_PER_MESSAGE} for ${runningBuild}` : OFFLINE_PAGE_MESSAGE
  })
}
