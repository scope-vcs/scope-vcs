import { ApplicationTopbar } from '@/components/application-topbar'
import { AppShell } from '@/components/app-shell'
import { PageContent } from '@/components/page-header'
import type { ReactNode } from 'react'

export const accessColumns = 'grid max-w-[600px] grid-cols-1 items-start gap-6 [overflow-wrap:anywhere] lg:max-w-[1000px] lg:grid-cols-[.7fr_1fr] lg:gap-16'

export function AccessLayout({ children, contextLabel }: { children: ReactNode; contextLabel: string }) {
  return (
    <AppShell header={<ApplicationTopbar contextLabel={contextLabel} />}>
      <PageContent className="lg:pt-[10vh]">
        <div className={accessColumns}>{children}</div>
      </PageContent>
    </AppShell>
  )
}
