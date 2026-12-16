export function presentationOrigin(value: unknown) {
  if (typeof value !== 'string' || !/^https:\/\/[a-z0-9.-]+(:[0-9]+)?$/i.test(value) || !URL.canParse(value)) return null
  return new URL(value).origin
}
