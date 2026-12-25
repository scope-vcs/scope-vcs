export const onServer = typeof document === 'undefined'

let currentRequest: (() => object) | null = null

export function servePagesFor(request: () => object) {
  currentRequest = request
}

export function perPage<T>(create: () => T): () => T {
  if (!onServer) {
    const value = create()
    return () => value
  }
  const pages = new WeakMap<object, { value: T }>()
  return () => {
    if (!currentRequest) throw new Error('Page state was used on the server outside a request, where it would be shared by every viewer.')
    const request = currentRequest()
    let page = pages.get(request)
    if (!page) pages.set(request, page = { value: create() })
    return page.value
  }
}
