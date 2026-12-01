import type {
  GitHubConnectionResponse,
  GitHubReviewBotResponse,
  GitHubUnlistedReviewBotResponse,
} from '../../api/types.generated'
import { REVIEW_REQUEST_COMMENT_MAX_CHARS } from '../../api/github-inputs'

const REVIEW_BOTS_LIMIT = 20
const LOGIN_MAX_CHARS = 39
const BOT_SUFFIX = '[bot]'

export const REVIEW_REQUEST_COMMENT_HINT = `Keep it to ${REVIEW_REQUEST_COMMENT_MAX_CHARS} characters.`

export function reviewBotLogins(text: string) {
  return text.split(/[\s,]+/).filter((login) => login.length > 0)
}

export function pasteReviewBotInput(current: string, start: number, end: number, pasted: string) {
  return `${current.slice(0, start)}${pasted.replace(/[\r\n]+/g, ' ')}${current.slice(end)}`
}

export function reviewBotsProblem(logins: string[]) {
  if (logins.length > REVIEW_BOTS_LIMIT) {
    return `A repository can list at most ${REVIEW_BOTS_LIMIT} review bots.`
  }
  const seen = new Set<string>()
  for (const login of logins) {
    if (!login.endsWith(BOT_SUFFIX)) {
      return `"${login}" is not a bot. Review bots are GitHub bot logins ending in [bot], like greptile-apps[bot]; people who can write to the repository are imported without being listed.`
    }
    const name = login.slice(0, -BOT_SUFFIX.length)
    if (
      name.length === 0
      || name.length > LOGIN_MAX_CHARS
      || name.startsWith('-')
      || name.endsWith('-')
      || !/^[A-Za-z0-9-]+$/.test(name)
    ) {
      return `"${login}" is not a GitHub bot login. Use a name like greptile-apps[bot].`
    }
    const key = login.toLowerCase()
    if (seen.has(key)) return `${login} is listed twice.`
    seen.add(key)
  }
  return null
}

export function reviewBotsWithAdded(
  bots: GitHubReviewBotResponse[],
  text: string,
): { bots: GitHubReviewBotResponse[]; problem: null } | { bots: null; problem: string | null } {
  const added = reviewBotLogins(text)
  if (added.length === 0) return { bots: null, problem: null }
  const next = [...bots, ...added.map((login) => ({ login, required: false }))]
  const problem = reviewBotsProblem(next.map((bot) => bot.login))
  return problem ? { bots: null, problem } : { bots: next, problem: null }
}

export function withoutReviewBot(bots: GitHubReviewBotResponse[], login: string): GitHubReviewBotResponse[] {
  return bots.filter((bot) => bot.login !== login)
}

export function withReviewBotRequired(
  bots: GitHubReviewBotResponse[],
  login: string,
  required: boolean,
): GitHubReviewBotResponse[] {
  return bots.map((bot) => bot.login === login ? { ...bot, required } : bot)
}

export function canListReviewBot(bots: GitHubReviewBotResponse[]) {
  return bots.length < REVIEW_BOTS_LIMIT
}

export function withListedReviewBot(bots: GitHubReviewBotResponse[], login: string): GitHubReviewBotResponse[] {
  return [...bots, { login, required: false }]
}

export function skippedReviewsText(bot: GitHubUnlistedReviewBotResponse) {
  const reviews = bot.review_count === 1 ? '1 review' : `${bot.review_count} reviews`
  const pulls = bot.pull_request_count === 1 ? '1 pull request' : `${bot.pull_request_count} pull requests`
  return `Skipped ${reviews} on ${pulls}`
}

export function reviewRequestCommentDraft(draft: string, saved: string | null) {
  const text = draft.trim()
  return {
    tooLong: Array.from(text).length > REVIEW_REQUEST_COMMENT_MAX_CHARS,
    changed: text !== (saved ?? ''),
  }
}

export function reviewBotsSummary(github: GitHubConnectionResponse) {
  const bots = github.review_bots.length
  return {
    pullRequests: github.connection?.open_review_bot_pull_requests === true,
    bots: bots === 1 ? '1 bot' : `${bots} bots`,
    skipped: github.unlisted_review_bots.length,
  }
}
