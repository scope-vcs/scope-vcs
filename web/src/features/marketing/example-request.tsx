import { DiffStatSummary } from '@/components/diff-stat'
import { ChevronDown, CircleCheck } from 'lucide-react'

const quickstart = {
  id: 'quickstart',
  name: 'Quickstart',
  topic: 'Setup guide',
  outcome: 'The example ran with a new account.',
  evidence: 'New account → key created → example completed',
  folders: ['docs/', 'sdk/'],
  ask: 'Can someone run the first example?',
  reply: 'The guide now creates an API key before the first command.',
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
  topic: 'Payment retries',
  outcome: 'Two attempts. One charge.',
  evidence: 'Order 1842 → connection lost → retry → 1 charge',
  folders: ['sdk/', 'web/', 'api/'],
  ask: 'Can a retry charge someone twice?',
  reply: 'Eli made retries reuse the same payment key.',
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
  topic: 'Failed deliveries',
  outcome: 'A 503 triggered a second delivery.',
  evidence: 'Attempt 1 → HTTP 503 → retry → HTTP 200',
  folders: ['sdk/', 'api/', 'jobs/'],
  ask: 'Will a webhook retry after a server error?',
  reply: 'Eli added retries after a server error.',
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
  const { name, folders, ask, reply, changes } = example
  return (
    <section className="grid gap-5 py-8 sm:grid-cols-2 sm:gap-8" id="example-request" aria-label="Example request">
      <div>
        <div className="view-label">{name} · {folders.length} folders</div>
        <h2 className="mt-3 max-w-[23ch] text-2xl leading-tight font-semibold tracking-tight">{ask}</h2>
      </div>
      <div className="min-w-0">
        <p className="text-[15px] leading-6">{reply}</p>
        <p className="mt-2 flex items-center gap-1.5 text-sm font-medium text-success-strong">
          <CircleCheck aria-hidden className="size-4 shrink-0" />{example.outcome}
        </p>
        <details className="group">
          <summary className="flex min-h-11 cursor-pointer flex-wrap items-center gap-x-3 text-sm hover:underline">
            Inspect example evidence
            <ChevronDown aria-hidden className="size-4 group-open:rotate-180" />
          </summary>
          <p className="mb-3 font-mono text-xs leading-5">{example.evidence}</p>
          <DiffStatSummary detail="exact" stat={changeSummary(example)} />
          {changes.map(({ file, lines }) => (
            <div key={file} className="mt-3 font-mono text-xs leading-5">
              <div className="bg-muted px-3 py-1.5">{file}</div>
              <pre className="whitespace-pre-wrap [overflow-wrap:anywhere]">
                {Object.entries(lines).map(([lineNumber, line]) => (
                  <span className="block px-3" data-sign={line[0]} key={lineNumber}>{line}</span>
                ))}
              </pre>
            </div>
          ))}
        </details>
      </div>
    </section>
  )
}
