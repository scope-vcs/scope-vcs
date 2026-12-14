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
    <table className="my-6 w-full table-fixed border-collapse border-t border-border text-[13px] leading-5 [&_td]:align-top max-sm:[&_td]:px-1.5 max-sm:[&_th]:px-1.5">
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
        <article className="grid max-w-[680px] items-start gap-6 [overflow-wrap:anywhere] lg:max-w-none lg:grid-cols-[1fr_minmax(0,680px)] lg:gap-16">
          <header className="lg:top-6 lg:[@media(min-height:30rem)]:sticky">
            <h1 className="page-title">{heading?.replace(/^# /, '')}</h1>
            <nav aria-label="On this page" className="mt-5 flex flex-wrap gap-x-5 gap-y-2 text-[13px] leading-5 text-muted-foreground lg:flex-col lg:items-start">
              {sections.map(section => (
                <a className="hover:text-success-strong hover:underline" href={`#${slug(section)}`} key={section}>{section}</a>
              ))}
            </nav>
          </header>
          <SafeMarkdown
            className="min-w-0 text-[15px] leading-7 [&>p:first-child]:mt-0"
            components={legalMarkdown}
            rehypePlugins={[rehypeSlug]}
          >
            {body.join('\n')}
          </SafeMarkdown>
        </article>
      </PageContent>
    </AppShell>
  )
}
