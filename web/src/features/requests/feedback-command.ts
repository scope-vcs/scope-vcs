import type { ViewId } from '../../api/types.generated'

const MAX_CLI_BODY_BYTES = 128 * 1024 - '--body='.length - 1

function shellQuote(value: string) {
  return `'${value.replaceAll("'", "'\\''")}'`
}

export function feedbackCommand(repo: string, publicView: ViewId, question: string, body: string) {
  return `scope request ask --repo ${shellQuote(repo)} --view ${shellQuote(publicView)} --body=${shellQuote(body)} -- ${shellQuote(question)}`
}

export function feedbackDraft(question: string, body: string) {
  const title = question.trim()
  const encoder = new TextEncoder()
  const questionTooLong = encoder.encode(title).length > 256
  const bodyTooLong = encoder.encode(body).length > MAX_CLI_BODY_BYTES
  const canPreview = Boolean(title && body.trim()) && !questionTooLong && !bodyTooLong
  return { title, questionTooLong, bodyTooLong, canPreview }
}
