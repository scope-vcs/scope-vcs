const RELOADED_KEY = 'scope-reloaded-for:'
const ROUTER_RELOADS_ONCE_PER_MESSAGE = 'Failed to fetch dynamically imported module'

export const refetchScriptsThenReloadOnce = `addEventListener('error',function(v){var s=v.target;if(s.localName!=='script'||s.type!=='module')return;Promise.allSettled(Array.from(document.querySelectorAll('link[rel=modulepreload]'),function(l){return fetch(l.href,{cache:'reload'}).then(function(r){return r.blob()})})).then(function(a){try{var k='${RELOADED_KEY}'+s.src;if(sessionStorage.getItem(k)||!a.some(function(f){return f.status==='fulfilled'}))return;sessionStorage.setItem(k,'1');location.reload()}catch(_){}})},true);`

export function reloadOncePerBuildForMissingAssets() {
  window.addEventListener('vite:preloadError', ({ payload }) => {
    const runningBuild = import.meta.url
    payload.message = `${ROUTER_RELOADS_ONCE_PER_MESSAGE} for ${runningBuild}`
  })
}
