import { ScriptOnce } from '@tanstack/react-router'

const redrawGuard = `(function(){var root=document.documentElement,drawn='scope-drawn-'+document.currentScript.nonce,drawnFor=person(),leftBy=null;function person(){return Array.from(new Set(document.cookie.split('; ').filter(function(c){return c.startsWith('__client_uat')&&!c.endsWith('=0')}).map(function(c){return c.split('=')[1]}))).sort().join()}function askAgain(){leftBy=null;Object.defineProperty(document,'cookie',{get:function(){return ''},set:function(){}});root.hidden=true;location.reload()}function wake(e){if(leftBy!==null&&(e.type==='pageshow'||document.visibilityState==='visible')&&(person()!==drawnFor||person()!==leftBy))askAgain()}try{if(sessionStorage.getItem(drawn))askAgain();sessionStorage.setItem(drawn,'1')}catch(_){}addEventListener('pagehide',function(){leftBy=person()});['focus','visibilitychange','pageshow'].forEach(function(name){addEventListener(name,wake,true)});addEventListener('pageshow',function(){leftBy=null})})()`

export function RedrawGuard() {
  return <ScriptOnce>{redrawGuard}</ScriptOnce>
}
