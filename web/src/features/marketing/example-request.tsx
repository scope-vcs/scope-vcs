import { DiffStatSummary } from '@/components/diff-stat'
import { ChevronDown, CircleCheck, GitPullRequest } from 'lucide-react'

const quickstart = {
  id: 'quickstart',
  name: 'Quickstart',
  outcome: 'The example ran with a new account.',
  evidence: 'New account → key created → example completed',
  folders: ['docs/', 'sdk/'],
  ask: 'Can a new user run the first example?',
  reply: 'The guide now explains how to create an API key before running the example.',
  changes: [
    { file: 'docs/quickstart.md', lines: [
      '+Create an API key in [Settings](/settings/keys).',
      '+Save it as SDK_API_KEY before running the example.',
      ' Run the example with `npm start`.',
      '-Next, create an API key in Settings.',
    ] },
  ],
}

const checkout = {
  id: 'checkout',
  name: 'Checkout',
  outcome: 'Two attempts. One charge.',
  evidence: 'Order 1842 → connection lost → retry → 1 charge',
  folders: ['sdk/', 'web/', 'api/'],
  ask: 'Can a retry charge someone twice?',
  reply: 'Retries now reuse the original payment key.',
  changes: [
    { file: 'api/checkout.ts', lines: [
      '-await charge(order)',
      '+await charge(order, {',
      '+  idempotencyKey: order.id,',
      '+})',
    ] },
    { file: 'api/checkout.test.ts', lines: [
      '+it("charges once on retry", async () => {',
      '+  await checkout(order)',
      '+  await checkout(order)',
      '+  expect(charges).toHaveLength(1)',
      '+})',
    ] },
  ],
}

const webhooks = {
  id: 'webhooks',
  name: 'Webhooks',
  outcome: 'A 503 triggered a second delivery.',
  evidence: 'Attempt 1 → HTTP 503 → retry → HTTP 200',
  folders: ['sdk/', 'api/', 'jobs/'],
  ask: 'Will a webhook retry after a server error?',
  reply: 'The worker now retries on 5xx responses as well as timeouts.',
  changes: [
    { file: 'jobs/webhooks.ts', lines: [
      '-if (timedOut) scheduleRetry(job)',
      '+if (timedOut || status >= 500) {',
      '+  scheduleRetry(job)',
      '+}',
    ] },
    { file: 'jobs/webhooks.test.ts', lines: [
      '+it("retries a 503", async () => {',
      '+  await deliver(job, unavailableServer)',
      '+  expect(retries).toContain(job)',
      '+})',
    ] },
  ],
}

export const examples = [quickstart, checkout, webhooks] as const
type Example = (typeof examples)[number]

function changeSummary({ changes }: Example) {
  const lines = changes.flatMap(change => change.lines)
  return {
    changed_files: changes.length,
    additions: lines.filter(line => line.startsWith('+')).length,
    deletions: lines.filter(line => line.startsWith('-')).length,
  }
}

export function ExampleRequest({ example }: { example: Example }) {
  const { ask, reply, changes } = example
  return (
    <section aria-label="Example request" id="example-request">
      <div className="flex items-center gap-2 text-sm font-medium sm:min-h-8">
        <GitPullRequest aria-hidden className="size-4" />
        Example request
        <span aria-hidden className="text-border-strong">/</span>
        <span className="text-success-strong">{example.name}</span>
      </div>
      <h3 className="mt-4 max-w-[30ch] text-2xl leading-tight font-semibold tracking-tight text-balance md:mt-7 lg:text-[28px]">{ask}</h3>
      <p className="mt-3 max-w-[50ch] text-[15px] leading-6 text-pretty text-muted-foreground">{reply}</p>
      <p className="mt-5 flex items-center gap-2 text-sm font-medium text-success-strong">
        <CircleCheck aria-hidden className="size-4 shrink-0" />{example.outcome}
      </p>
      <p className="mt-1 pl-6 font-mono text-xs leading-5 text-muted-foreground">{example.evidence}</p>
      <details className="group mt-5 border-t border-border">
        <summary className="flex min-h-12 cursor-pointer flex-wrap items-center gap-x-3 text-sm hover:text-success-strong">
          <span className="font-medium">View diff</span>
          <DiffStatSummary className="ml-auto text-[13px] text-muted-foreground" detail="exact" stat={changeSummary(example)} />
          <ChevronDown aria-hidden className="size-4 group-open:rotate-180" />
        </summary>
        {changes.map(({ file, lines }) => (
          <div key={file} className="mb-3 font-mono text-xs leading-5">
            <div className="bg-muted px-3 py-1.5">{file}</div>
            <pre className="whitespace-pre-wrap [overflow-wrap:anywhere]">
              {Object.entries(lines).map(([lineNumber, line]) => (
                <span className="block px-3" data-sign={line[0]} key={lineNumber}>{line}</span>
              ))}
            </pre>
          </div>
        ))}
      </details>
    </section>
  )
}
