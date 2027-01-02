import type { RepoConfigFileRule, VisibilityRequestResponse } from '@/api/types.generated'
import { PagedFileList } from '@/components/long-list'
import { deepEqual } from '@/lib/structural-sharing'
import { useRepoViews } from './repo-layout-context'

function Path({ path }: { path: string }) {
  return <code className="whitespace-break-spaces [unicode-bidi:isolate]">{path.replace(/[\p{Cc}\p{Cf}]/gu,
    char => '\\u{' + char.codePointAt(0)?.toString(16) + '}')}</code>
}

function Rule({ rule }: { rule?: RepoConfigFileRule }) {
  const views = useRepoViews()
  return !rule ? <span className="text-muted-foreground">—</span> : (
    <span><Path path={rule.path} /> → <code>{rule.zone}</code>
      {views.zoneKind(rule.zone) === 'anyone' && <span className="font-medium text-warning-strong"> · Anyone</span>}
    </span>
  )
}

export function VisibilityImpact({ request }: { request: Pick<VisibilityRequestResponse, 'before' | 'after' | 'changes'> }) {
  const views = useRepoViews()
  const { before, after, changes } = request
  const files = changes.filter(change => !change.history_only)
  const published = files.filter(change => views.zoneKind(change.before_zone) !== 'anyone' && views.zoneKind(change.after_zone) === 'anyone')
  const restricted = files.filter(change => views.zoneKind(change.before_zone) === 'anyone' && views.zoneKind(change.after_zone) !== 'anyone')
  const history = changes.length - files.length
  const publicDefault = views.zoneKind(after.default) === 'anyone'
  const publicRules = after.rules.some(rule => views.zoneKind(rule.zone) === 'anyone')
  const rows = Math.max(before.rules.length, after.rules.length)
  return (
    <>
      <div className="border-y border-border py-3">
        <h4 className="font-medium">
          {files.length} current {files.length === 1 ? 'file' : 'files'} affected
          {history > 0 && <> · {history} in history only</>}
        </h4>
        {published.length > 0 && (
          <p className="mt-1 font-medium text-warning-strong">
            {published.length} {published.length === 1 ? 'file becomes' : 'files become'} public. Anyone can read and copy the contents.
          </p>
        )}
        {restricted.length > 0 && (
          <p className="mt-1">
            {restricted.length} {restricted.length === 1 ? 'file stops' : 'files stop'} being public on Scope. This won’t restrict a separate GitHub copy.
          </p>
        )}
        {changes.length > 0 && (
          <>
            <PagedFileList
              className="mt-2 max-h-[45vh] overflow-y-auto text-[13px] [--row-height:4.7rem] sm:[--row-height:3.3rem]"
              rowClassName="grid gap-x-4 gap-y-1 py-2 sm:grid-cols-2"
              rowKey={change => JSON.stringify([change.path, change.before_zone])}
              rows={changes}
              renderRow={change => (
                <>
                  <div>
                    <Path path={change.path} />
                    <p className="text-xs text-muted-foreground">
                      {change.history_only ? `History only · ${change.before_zone}` : `${change.before_zone} → ${change.after_zone}`}
                    </p>
                  </div>
                  <div>
                    {change.history_only ? <p>Remove earlier versions from this zone.</p> : (
                      <>
                        {change.gained.length > 0 && <p>New readers · {change.gained.join(', ')}</p>}
                        {change.lost.length > 0 && <p>Access removed · {change.lost.join(', ')}</p>}
                        {!change.gained.length && !change.lost.length && <p>Same readers</p>}
                      </>
                    )}
                  </div>
                </>
              )}
            />
            <p className="mt-2 text-xs text-muted-foreground">
              Approval removes earlier versions of affected files from the original zone’s history.
              Only the current files move. People may keep copies they already have.
            </p>
            <p className="mt-2 text-warning-strong">
              Checkouts of the affected zones may need a fresh clone. Open requests that touch those zones may need a new revision, even for unrelated files.
            </p>
          </>
        )}
      </div>
      <section className="space-y-2">
        <h4 className="font-medium">Rules for current and future files</h4>
        <p>Unmatched files · {before.default !== after.default && <><code>{before.default}</code> → </>}<code>{after.default}</code></p>
        {(publicDefault || publicRules) && (
          <p className="text-warning-strong">
            {publicDefault && 'Anyone can read new files without a matching rule. '}
            {publicRules && 'Rules marked “Anyone” also apply to future files.'}
          </p>
        )}
        {rows > 0 && (
          <table className="w-full table-fixed text-left text-[13px] leading-5">
            <thead className="text-foreground">
              <tr><th className="w-8">#</th><th>Before</th><th>Proposed</th></tr>
            </thead>
            <tbody>
              {Array.from({ length: rows }, (_, index) => (
                <tr key={index} className={deepEqual(before.rules[index], after.rules[index]) ? 'text-foreground' : 'bg-muted font-medium'}>
                  <th className="py-1 align-top font-normal tabular-nums">{index + 1}</th>
                  <td className="py-1 pr-2 align-top"><Rule rule={before.rules[index]} /></td>
                  <td className="py-1 align-top"><Rule rule={after.rules[index]} /></td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </section>
    </>
  )
}
