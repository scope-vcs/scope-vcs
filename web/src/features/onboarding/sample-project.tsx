import { repoViews } from '@/api/repo-views'
import { Button } from '@/components/ui/button'
import { ArrowLeft, Eye, GitMerge } from 'lucide-react'
import { useState, type ReactNode } from 'react'
import { FileChoices } from './file-choices'
import { zoneOf, type Assignments } from './sharing'
import { ViewPreview } from './view-preview'

export const folders = ['server', 'docs', 'sdk', 'cli', 'billing']
const examples = [
  ['/sdk/client.ts', 'Allow more time on slow connections', 'timeout = 5000', 'timeout = 10000'],
  ['/docs/start.md', 'Explain how to get started', 'Run Orbit', 'Run orbit init'],
  ['/cli/index.ts', 'Retry a failed download', 'retries = 0', 'retries = 1'],
  ['/server/app.ts', 'Use a configurable port', 'port = 3000', 'port = env.PORT ?? 3000'],
  ['/billing/price.ts', 'Show cents on invoices', 'price.toFixed(0)', 'price.toFixed(2)'],
] as const
const files = examples.flatMap(([path]) => [path, path.slice(0, path.lastIndexOf('/')) + '/LICENSE']).map(path => ({ path, label: 'private' }))

const zones = ['public', 'team', 'private']

function sampleViews() {
  return repoViews({ zones, views: [
    { id: 'public', name: 'Public', zones: ['public'], readers: 'anyone' },
    { id: 'team', name: 'Team', zones: ['public', 'team'], readers: 'assigned' },
    { id: 'private', name: 'Full', zones: 'all', readers: 'assigned' },
  ] })
}

export function sampleSelection(): Assignments {
  return new Map([['/docs/**', 'public'], ['/sdk/**', 'public'], ['/cli/**', 'public'], ['/server/**', 'team']])
}

export function SampleProject({ finish }: { finish: ReactNode }) {
  const [paths, setPaths] = useState(sampleSelection)
  const [preview, setPreview] = useState(false)
  const [merged, setMerged] = useState(false)
  if (preview) {
    return (
      <>
        <SamplePreview paths={paths} finish={finish} merged={merged} onMerge={() => setMerged(!merged)} />
        <Button type="button" className="mt-3" variant="ghost" onClick={() => { setPreview(false); setMerged(false) }}><ArrowLeft />Edit zones</Button>
      </>
    )
  }
  return (
    <>
      <p className="mb-4 text-sm text-muted-foreground">Each file belongs to one zone. Try moving cli/ to Team.</p>
      <FileChoices files={files} paths={paths} zones={zones} onChange={setPaths} />
      <div className="mt-5 flex flex-wrap items-center justify-between gap-3">
        {finish}
        <Button type="button" onClick={() => setPreview(true)}><Eye />See views</Button>
      </div>
    </>
  )
}

export function SamplePreview({ paths, finish, merged, onMerge }: {
  paths: Assignments
  finish: ReactNode
  merged: boolean
  onMerge: () => void
}) {
  const [views] = useState(sampleViews)
  const assigned = files.map(({ path }) => ({ path, label: zoneOf(paths, path, 'private') }))
  const change = examples.find(([path]) => zoneOf(paths, path, 'private') === 'public')
  return (
    <div className="min-w-0 space-y-6 rounded-xl border bg-background p-4 text-sm sm:p-6">
      <div className="space-y-3">
        <h3 className="text-base font-semibold">Who sees what?</h3>
        <ViewPreview files={assigned} views={views} zones={zones} paths={paths} />
      </div>
      {change ? (
        <div className="space-y-3">
          <h3 className="text-base font-semibold">Alex suggests a fix</h3>
          <div className="overflow-hidden rounded-lg border bg-card">
            <div className="px-4 py-3">
              <p className="font-medium">{change[1]}</p>
              <code className="text-xs text-muted-foreground">{change[0]}</code>
            </div>
            <pre className="overflow-x-auto border-y text-xs leading-7"><del className="block bg-danger-soft px-4 text-danger-strong no-underline">− {change[2]}</del><ins className="block bg-success-soft px-4 text-success-strong no-underline">+ {change[3]}</ins></pre>
            <div className="flex flex-wrap items-center gap-3 px-4 py-3">
              <Button variant="secondary" onClick={onMerge} type="button"><GitMerge />{merged ? 'Undo' : 'Merge sample fix'}</Button>
              <span role="status" className="text-success-strong">{merged && 'Merged into the same project.'}</span>
            </div>
          </div>
        </div>
      ) : <p>Move a code file to Public to try reviewing a fix.</p>}
      {finish}
    </div>
  )
}
