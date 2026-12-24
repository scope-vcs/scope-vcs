export const folders = [
  { path: 'docs/' },
  { path: 'sdk/' },
  { path: 'web/' },
  { path: 'api/' },
  { path: 'jobs/' },
] as const

export type FolderPath = (typeof folders)[number]['path']

export type Example = {
  id: 'quickstart' | 'checkout' | 'limits'
  person: string
  folders: readonly FolderPath[]
  changed: FolderPath
  ask: string
  reply: string
}

export const defaultExample: Example = {
  id: 'checkout',
  person: 'Payments contractor',
  folders: ['sdk/', 'web/', 'api/'],
  changed: 'sdk/',
  ask: 'Can a retry charge someone twice?',
  reply: 'Retries now reuse the original payment key.',
}

export const examples: readonly Example[] = [
  {
    id: 'quickstart',
    person: 'Docs writer',
    folders: ['docs/', 'sdk/'],
    changed: 'docs/',
    ask: 'Can a new user run the first example?',
    reply: 'The guide now explains how to create an API key before running the example.',
  },
  defaultExample,
  {
    id: 'limits',
    person: 'On-call engineer',
    folders: ['sdk/', 'api/', 'jobs/'],
    changed: 'api/',
    ask: 'Rate-limit API keys with a token bucket',
    reply: 'Replaces the fixed one-second window with a token bucket.',
  },
]
