import { ApplicationTopbar } from '@/components/application-topbar'
import { AppShell } from '@/components/app-shell'
import { markdownComponents } from '@/components/markdown-components'
import { PageContent } from '@/components/page-header'
import { SafeMarkdown } from '@/components/safe-markdown'
import { slug } from 'github-slugger'
import type { Components } from 'react-markdown'
import rehypeSlug from 'rehype-slug'

const legalMarkdown: Components = {
  ...markdownComponents('document'),
  h2: ({ children, id }) => (
    <h2 className="mt-9 mb-3 scroll-mt-8 text-xl leading-tight font-semibold tracking-tight" id={id} tabIndex={-1}>
      {children}
    </h2>
  ),
  p: ({ children }) => {
    if (typeof children === 'string' && children.startsWith('Location analytics update prepared')) {
      return (
        <aside className="my-5 border-l-2 border-border-strong pl-4 text-sm leading-6">
          <h2 className="mb-1 font-semibold">Planned change</h2>
          <p>{children}</p>
        </aside>
      )
    }
    return <p className="my-4 text-pretty">{children}</p>
  },
  table: ({ children }) => (
    <table className="my-6 w-full table-fixed border-collapse border-t border-border text-[13px] leading-5">
      {children}
    </table>
  ),
}

export function LegalDocumentPage({ source }: { source: string }) {
  const [heading, ...body] = source.split('\n')
  const sections = Array.from(source.matchAll(/^## (.+)$/gm), match => match[0].slice(3).trim())
  return (
    <AppShell header={<ApplicationTopbar />}>
      <PageContent>
        <article className="mx-auto max-w-[680px] text-[15px] leading-7 [overflow-wrap:anywhere]">
          <h1 className="text-3xl font-semibold tracking-tight sm:text-4xl">{heading?.replace(/^# /, '')}</h1>
          <nav aria-label="On this page" className="my-6 flex flex-wrap gap-x-5 gap-y-2 border-y border-border py-4 text-[13px] leading-5">
            {sections.map(section => (
              <a className="text-success-strong hover:underline" href={`#${slug(section)}`} key={section}>{section}</a>
            ))}
          </nav>
          <SafeMarkdown components={legalMarkdown} rehypePlugins={[rehypeSlug]}>{body.join('\n')}</SafeMarkdown>
        </article>
      </PageContent>
    </AppShell>
  )
}
