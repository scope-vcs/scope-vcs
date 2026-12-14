import { TextSkeleton } from '@/components/ui/skeleton'
import { ApplicationPendingShell } from '@/components/application-pending-shell'
import { ProfileSection } from './profile-section'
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
          <ProfileSection />
          <CliAccessSection>
            <TextSkeleton length="medium" />
          </CliAccessSection>
          <AccountDataSection />
        </SettingsLayout>
      </div>
    </ApplicationPendingShell>
  )
}
