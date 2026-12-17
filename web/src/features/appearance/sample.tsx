import { FileCode, Folder, GitPullRequest, Moon, Sun } from 'lucide-react'
import type { RepoSummaryResponse } from '@/api/types.generated'
import type { ThemeType } from '@/lib/use-theme-type'
import { surfaces, type Surface, type Style } from './theme'
import { variables } from './variables'

export function Sample({ style, surface, mode, changeSurface, toggle, repo }: {
  style: Style; surface: Surface; mode: ThemeType; repo?: RepoSummaryResponse
  changeSurface: (surface: Surface) => void; toggle: () => void
}) {
  const Icon = mode === 'dark' ? Sun : Moon
  return <div className="theme-sample">
    <div className="theme-tabs" role="group" aria-label="Preview page">
      {surfaces.map(name => <button key={name} type="button" aria-pressed={surface === name} onClick={() => changeSurface(name)}>{name}</button>)}
      <button type="button" className="ml-auto" onClick={toggle} aria-label={mode === 'dark' ? 'Preview light' : 'Preview dark'}><Icon size={16} /></button>
    </div>
    <div className={'theme-paper ' + mode} style={{ ...variables(style, mode, true), colorScheme: mode }}>
      <div className="theme-crumb">{repo?.name ?? 'relay'}<span>/</span>{surface === 'home' ? 'Home' : surface === 'request' ? 'Requests' : 'src / retry.ts'}</div>
      {surface === 'home' ? <>
        <strong>{repo?.name ?? 'Relay'}</strong>
        <p>{repo ? repo.description ?? 'Repository overview' : 'A small service for delivering webhooks with reliable retries.'}</p>
        <div className="theme-line"><Folder size={15} />src</div>
        <div className="theme-line"><FileCode size={15} />README.md</div>
      </> : surface === 'request' ? <>
        <strong>How long until the next attempt?</strong>
        <div className="theme-graph">
          {[1, 2, 3, 4].map(index => <div key={index}><span>0{index}</span><i style={{ width: index * 25 + '%' }} />{250 * index} ms</div>)}
        </div>
        <div className="theme-line"><GitPullRequest size={15} />Retry timing<span className="ml-auto">2 files</span></div>
      </> : <pre><code><b>export function</b> <em>retry</em>(attempt) {'{\n'}
        {surface === 'diff' && <span className="block bg-danger-soft text-danger">−  return attempt * 100</span>}
        <span className={surface === 'diff' ? 'block bg-success-soft' : 'block'}>{surface === 'diff' ? '+' : ' '}  <b>return</b> attempt * <u>250</u></span>{'}'}</code></pre>}
    </div>
  </div>
}
