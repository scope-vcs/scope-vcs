export const readNonce = (page) => page.locator('script[nonce]').first().evaluate((script) => script.nonce)

export async function expectFreshPage(page, previousNonce) {
  await page.waitForFunction((previous) => {
    const script = document.querySelector('script[nonce]')
    return script && script.nonce !== previous
  }, previousNonce)
  await page.getByRole('navigation', { name: 'Primary' }).waitFor()
}

export const comeBack = (page, { leavesAs = 0, signedInAt, wakesAs = signedInAt }) => page.evaluate(([leaving, current, woken]) => {
  document.cookie = `__client_uat=${leaving}; path=/`
  dispatchEvent(new PageTransitionEvent('pagehide', { persisted: true }))
  document.cookie = `__client_uat=${current}; path=/`
  document.dispatchEvent(new Event('visibilitychange', { bubbles: true }))
  document.cookie = `__client_uat=${woken}; path=/`
  dispatchEvent(new PageTransitionEvent('pageshow', { persisted: true }))
  return document.body.hidden
}, [leavesAs, signedInAt, wakesAs])
