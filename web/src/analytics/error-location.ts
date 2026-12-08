const bundleLocation = String.raw`(https?:\/\/[^\s()@]+?)\/assets\/([\w.-]{1,120}\.js):(\d{1,7}):(\d{1,7})`
const stackFramePatterns = [
  new RegExp(String.raw`^\s+at (?:[^()]*\()?${bundleLocation}\)?$`),
  new RegExp(String.raw`^[^\s@]*@${bundleLocation}$`),
]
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
  for (const stackLine of stackLinesAfterMessage(error.stack, error.message)) {
    const match = stackFramePatterns.map((pattern) => pattern.exec(stackLine)).find(Boolean)
    if (!match || match[1] !== origin) continue
    frames.push(`${match[2]}:${match[3]}:${match[4]}`)
    if (frames.length === maxFrames) break
  }
  return frames.length ? frames.join(' ') : null
}

function stackLinesAfterMessage(stack: string, message: string) {
  const header = message ? stack.indexOf(`: ${message}`) : -1
  const frames = header >= 0 && !stack.slice(0, header).includes('\n')
    ? stack.slice(header + message.length + 2)
    : stack
  return frames.split('\n')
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
