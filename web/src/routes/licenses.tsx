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
        <div className="mx-auto max-w-[700px]">
          <PageHeader title="Licenses" description="Scope and the software it includes." />
          <ul className="mt-7 divide-y divide-border border-y border-border">
            {documents.map(({ title, description, href }) => (
              <li key={href}>
                <a className="group flex items-center justify-between gap-4 py-4 hover:bg-muted" href={href} rel="noopener" target="_blank">
                  <span>
                    <span className="font-medium group-hover:underline">{title}</span>
                    <span className="mt-1 block text-[13px] leading-5 text-muted-foreground">{description}</span>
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
