import { DiffStatSummary } from '@/components/diff-stat'
import { ChevronDown } from 'lucide-react'

const quickstart = {
  id: 'quickstart',
  name: 'Quickstart',
  question: 'Is setup clear?',
  folders: ['docs/', 'sdk/'],
  ask: 'Where did you get stuck setting up the SDK?',
  reply: 'The first example needs an API key. I moved that step above the example and linked to the dashboard.',
  changes: [
    { file: 'docs/quickstart.md', lines: [
      '+Create an API key in [Settings](/settings/keys).',
      '+Save it as SDK_API_KEY before running the example.',
      ' Run the example with `npm start`.',
      '-Next, create an API key in Settings.',
    ] },
  ],
}

export const checkout = {
  id: 'checkout',
  name: 'Checkout',
  question: 'Can you pay twice?',
  folders: ['sdk/', 'web/', 'api/'],
  ask: 'Can a retry charge someone twice?',
  reply: 'I got charged twice when the connection dropped. I fixed it so retries use the same payment key.',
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
  question: 'Do retries work?',
  folders: ['sdk/', 'api/', 'jobs/'],
  ask: 'Will a webhook retry after a server error?',
  reply: 'It retried after a timeout but stopped after a 503. I added retries for server errors and a test for that case.',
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

export const examples = [quickstart, checkout, webhooks]
export type Example = (typeof examples)[number]

export function changeSummary({ changes }: Example) {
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
    <section className="example-request" id="example-request" aria-label="Example request">
      <div>
        <div className="view-label">Example request</div>
        <h2>{ask}</h2>
        <p className="text-sm text-muted-foreground">{name} view · {folders.length} folders shared</p>
      </div>
      <div>
        <div className="view-label">Contributor reply</div>
        <p className="example-reply">{reply}</p>
        <details
          className="group"
          onToggle={event => {
            if (event.currentTarget.open) event.currentTarget.scrollIntoView({ block: 'nearest' })
          }}
        >
          <summary className="group/summary flex min-h-11 cursor-pointer flex-wrap items-center gap-x-6 text-sm">
            <DiffStatSummary detail="exact" stat={changeSummary(example)} />
            <span className="inline-flex items-center gap-1.5 font-medium text-success-strong group-hover/summary:underline">
              <span className="group-open:hidden">Review changes</span>
              <span className="hidden group-open:inline">Hide changes</span>
              <ChevronDown aria-hidden className="size-4 group-open:rotate-180" />
            </span>
          </summary>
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
