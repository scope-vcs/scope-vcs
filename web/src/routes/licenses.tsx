import { ApplicationTopbar } from '@/components/application-topbar'
import { AppShell } from '@/components/app-shell'
import { PageContent, PageHeader } from '@/components/page-header'
import { createFileRoute } from '@tanstack/react-router'
import { ArrowUpRight } from 'lucide-react'

export const Route = createFileRoute('/licenses')({
  head: () => ({ meta: [{ title: 'Licenses · Scope' }] }),
  component: LicensesRoute,
})

const documents = [
  { title: 'Apache License 2.0', description: 'The license for Scope’s own code.', href: '/LICENSE.txt' },
  { title: 'Scope attribution notice', description: 'Copyright and attribution for Scope.', href: '/NOTICE.txt' },
  { title: 'Third-party licenses and notices', description: 'License texts and credits for the software included in the web app.', href: '/third-party-licenses.txt' },
]

function LicensesRoute() {
  return (
    <AppShell header={<ApplicationTopbar />}>
      <PageContent>
        <div className="grid max-w-[680px] items-start gap-6 lg:max-w-none lg:grid-cols-[1fr_minmax(0,680px)] lg:gap-16">
          <PageHeader title="Licenses" description="Scope and the software it includes." />
          <ul className="divide-y divide-border">
            {documents.map(({ title, description, href }) => (
              <li key={href}>
                <a className="group flex items-center justify-between gap-4 py-5 hover:text-success-strong in-[li:first-child]:pt-1" href={href} rel="noopener" target="_blank">
                  <span>
                    <span className="font-medium group-hover:underline">{title}</span>
                    <span className="mt-1 block text-sm leading-5 text-pretty text-muted-foreground">{description}</span>
                  </span>
                  <ArrowUpRight aria-hidden className="size-4 shrink-0 text-muted-foreground" />
                </a>
              </li>
            ))}
          </ul>
        </div>
      </PageContent>
    </AppShell>
  )
}
