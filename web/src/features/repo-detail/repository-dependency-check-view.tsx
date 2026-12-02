import type { RepoViews } from '../../api/repo-views'
import type { DependencyCheckDetails } from './repository-dependency-model'

export function DependencyCheckDetailsBody({
  details: { coverage, report },
  onSelectFilePath,
  views,
}: {
  details: DependencyCheckDetails
  onSelectFilePath: (path: string) => void
  views: Pick<RepoViews, 'name'>
}) {
  return (
    <>
      {report.findings.length > 0 && (
        <ul aria-label="Files importing files some readers can't see" className="max-w-4xl">
          {report.findings.map((finding) => (
            <li
              className="grid grid-cols-[minmax(0,1fr)_1rem_minmax(0,1fr)] items-center gap-x-2 gap-y-1 border-t border-border py-2.5 sm:gap-x-4"
              key={`${finding.source_path}\0${finding.target_path}`}
            >
              <DependencyPath
                onSelectFilePath={onSelectFilePath}
                path={finding.source_path}
                tone="source"
                viewName={views.name(finding.source_label)}
              />
              <span aria-label="imports" className="text-center text-muted-foreground">→</span>
              <DependencyPath
                onSelectFilePath={onSelectFilePath}
                path={finding.target_path}
                tone={finding.severity === 'Anyone' ? 'anyone' : 'assigned'}
                viewName={views.name(finding.target_label)}
              />
              <p className="col-span-3 text-muted-foreground">
                Hidden from {finding.exposed_views.map((view) => views.name(view)).join(', ')}
              </p>
            </li>
          ))}
        </ul>
      )}
      {report.gaps.length > 0 && (
        <div className={report.findings.length > 0 ? 'mt-3' : undefined}>
          <p className="font-medium text-foreground">Coverage gaps</p>
          <ul aria-label="Dependency check coverage gaps" className="mt-1 max-w-4xl">
            {report.gaps.map((gap) => (
              <li className="border-t border-border py-2 text-muted-foreground" key={`${gap.path}\0${gap.reason}`}>
                {gap.path === '.' ? (
                  <span className="mr-2 font-medium text-foreground">Repository</span>
                ) : (
                  <button
                    className="mr-2 break-all rounded text-left font-mono text-foreground hover:underline focus-visible:outline-2 focus-visible:outline-ring"
                    onClick={() => onSelectFilePath(gap.path)}
                    type="button"
                  >
                    {gap.path}
                  </button>
                )}
                <span>{gap.reason}</span>
              </li>
            ))}
          </ul>
        </div>
      )}
      <p className="mt-3 max-w-4xl text-xs leading-4 text-muted-foreground">
        {coverage}
      </p>
    </>
  )
}

const pathTones = {
  anyone: 'text-danger-strong',
  assigned: 'text-warning-strong',
  source: 'text-foreground',
} as const

export function DependencyPath({
  onSelectFilePath,
  path,
  tone,
  viewName,
}: {
  onSelectFilePath: (path: string) => void
  path: string
  tone: keyof typeof pathTones
  viewName: string
}) {
  return (
    <button
      className="min-w-0 rounded text-left font-mono hover:underline focus-visible:outline-2 focus-visible:outline-ring"
      onClick={() => onSelectFilePath(path)}
      type="button"
    >
      <span className="mb-0.5 block font-sans text-xs text-muted-foreground">{viewName} file</span>
      <span className={`block break-all ${pathTones[tone]}`}>{path}</span>
    </button>
  )
}
