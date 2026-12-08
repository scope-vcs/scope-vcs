const bundleFramePattern = /(https?:\/\/[^\s()@]+?)\/assets\/([\w.-]{1,120}\.js):(\d{1,7}):(\d{1,7})/g
const safeFramePattern = /^[\w.-]{1,120}\.js:\d{1,7}:\d{1,7}$/
const codeDefinedNamePattern = /^[A-Z][A-Za-z]{2,39}$/
const builtInErrorNames = new Set([
  'AggregateError',
  'Error',
  'EvalError',
  'RangeError',
  'ReferenceError',
  'SyntaxError',
  'TypeError',
  'URIError',
])
const maxFrames = 5

export function frontendErrorFrames(error: unknown, origin: string): string | null {
  if (!(error instanceof Error) || typeof error.stack !== 'string') return null
  const frames: string[] = []
  for (const [, frameOrigin, file, line, column] of error.stack.matchAll(bundleFramePattern)) {
    if (frameOrigin !== origin) continue
    frames.push(`${file}:${line}:${column}`)
    if (frames.length === maxFrames) break
  }
  return frames.length ? frames.join(' ') : null
}

export function frontendErrorName(error: unknown): string | null {
  return error instanceof Error ? safeFrontendErrorName(error.name) : null
}

export function safeFrontendErrorFrames(value: unknown): string | null {
  if (typeof value !== 'string') return null
  const frames = value.split(' ')
  return frames.length <= maxFrames && frames.every((frame) => safeFramePattern.test(frame)) ? value : null
}

export function safeFrontendErrorName(value: unknown): string | null {
  return typeof value === 'string' && codeDefinedNamePattern.test(value) && !builtInErrorNames.has(value)
    ? value
    : null
}
