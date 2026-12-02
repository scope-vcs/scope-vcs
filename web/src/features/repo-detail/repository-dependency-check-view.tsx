import type { RepoViews } from '../../api/repo-views'
import type { DependencyCheckDetails } from './repository-dependency-model'

export function DependencyCheckDetailsBody({
  details: { coverage, report },
  onSelectFilePath,
  views,
}: {
  details: DependencyCheckDetails
  onSelectFilePath: (path: string) => void
  views: Pick<RepoViews, 'anyone' | 'full' | 'name'>
}) {
  return (
    <>
      {report.findings.length > 0 && (
        <ul aria-label="Public files importing private files" className="max-w-4xl">
          {report.findings.map((finding) => (
            <li
              className="grid grid-cols-[minmax(0,1fr)_1rem_minmax(0,1fr)] items-center gap-2 border-t border-border py-2.5 sm:gap-4"
              key={`${finding.source_path}\0${finding.target_path}`}
            >
              <DependencyPath
                visibility="open"
                onSelectFilePath={onSelectFilePath}
                path={finding.source_path}
                viewName={views.anyone === null ? 'Open' : views.name(views.anyone)}
              />
              <span aria-label="imports" className="text-center text-muted-foreground">→</span>
              <DependencyPath
                visibility="restricted"
                onSelectFilePath={onSelectFilePath}
                path={finding.target_path}
                viewName={views.full === null ? 'Restricted' : views.name(views.full)}
              />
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

function DependencyPath({
  visibility,
  onSelectFilePath,
  path,
  viewName,
}: {
  visibility: 'open' | 'restricted'
  onSelectFilePath: (path: string) => void
  path: string
  viewName: string
}) {
  return (
    <button
      className="min-w-0 rounded text-left font-mono hover:underline focus-visible:outline-2 focus-visible:outline-ring"
      onClick={() => onSelectFilePath(path)}
      type="button"
    >
      <span className="mb-0.5 block font-sans text-xs text-muted-foreground">{viewName} file</span>
      <span className={`block break-all ${visibility === 'open' ? 'text-success-strong' : 'text-danger-strong'}`}>{path}</span>
    </button>
  )
}
