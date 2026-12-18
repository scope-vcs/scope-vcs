import { CircleCheck, GitPullRequest } from 'lucide-react'

export const repository = [
  { folder: 'docs/', files: ['quickstart.md', 'webhooks.md'] },
  { folder: 'sdk/', files: ['client.ts', 'retry.ts'] },
  { folder: 'web/', files: ['checkout.tsx', 'settings.tsx'] },
  { folder: 'api/', files: ['checkout.ts', 'checkout.test.ts'] },
  { folder: 'jobs/', files: ['webhooks.ts', 'webhooks.test.ts'] },
] as const

const quickstart = {
  id: 'quickstart',
  name: 'Quickstart',
  person: 'Docs writer',
  outcome: 'The example ran with a new account.',
  evidence: 'New account → key created → example completed',
  folders: ['docs/', 'sdk/'],
  changed: ['docs/quickstart.md'],
  ask: 'Can a new user run the first example?',
  reply: 'The guide now explains how to create an API key before running the example.',
}

const checkout = {
  id: 'checkout',
  name: 'Checkout',
  person: 'Payments contractor',
  outcome: 'Two attempts. One charge.',
  evidence: 'Order 1842 → connection lost → retry → 1 charge',
  folders: ['sdk/', 'web/', 'api/'],
  changed: ['api/checkout.ts', 'api/checkout.test.ts'],
  ask: 'Can a retry charge someone twice?',
  reply: 'Retries now reuse the original payment key.',
}

const webhooks = {
  id: 'webhooks',
  name: 'Webhooks',
  person: 'On-call engineer',
  outcome: 'A 503 triggered a second delivery.',
  evidence: 'Attempt 1 → HTTP 503 → retry → HTTP 200',
  folders: ['sdk/', 'api/', 'jobs/'],
  changed: ['jobs/webhooks.ts', 'jobs/webhooks.test.ts'],
  ask: 'Will a webhook retry after a server error?',
  reply: 'The worker now retries on 5xx responses as well as timeouts.',
}

export const examples = [quickstart, checkout, webhooks] as const
export type Example = (typeof examples)[number]

export function ExampleRequest({ example }: { example: Example }) {
  const { ask, reply } = example
  return (
    <section aria-label="Example request" className="landing-enter" id="example-request">
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-[13px] text-muted-foreground">
        <GitPullRequest aria-hidden className="size-4 text-success-strong" />
        <span>Request from the <span className="font-medium text-foreground">{example.person}</span></span>
      </div>
      <h3 className="mt-4 max-w-[26ch] text-2xl leading-[1.15] font-semibold tracking-[-0.025em] text-balance lg:text-[1.75rem]">{ask}</h3>
      <p className="mt-3 max-w-[48ch] text-[15px] leading-6 text-pretty text-muted-foreground">{reply}</p>
      <div className="mt-5 border-l-2 border-success pl-3">
        <p className="flex items-center gap-2 text-sm font-medium text-success-strong">
          <CircleCheck aria-hidden className="size-4 shrink-0" />{example.outcome}
        </p>
        <p className="mt-1 text-xs leading-5 text-muted-foreground">{example.evidence}</p>
      </div>
    </section>
  )
}
