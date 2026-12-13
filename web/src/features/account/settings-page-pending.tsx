import { TextSkeleton } from '@/components/ui/skeleton'
import { ApplicationPendingShell } from '@/components/application-pending-shell'
import { ThemeSection } from './theme-section'
import {
  CliAccessSection,
  AccountDataSection,
  SettingsLayout,
} from './settings-sections'

export function SettingsPagePending() {
  return (
    <ApplicationPendingShell contextLabel="Settings" label="Loading settings">
      <div className="py-8 lg:py-10">
        <SettingsLayout>
          <CliAccessSection>
            <TextSkeleton length="medium" />
          </CliAccessSection>
          <ThemeSection />
          <AccountDataSection />
        </SettingsLayout>
      </div>
    </ApplicationPendingShell>
  )
}
