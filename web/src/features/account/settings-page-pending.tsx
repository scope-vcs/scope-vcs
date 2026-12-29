import { TextSkeleton } from '@/components/ui/skeleton'
import { ApplicationPendingShell } from '@/components/application-pending-shell'
import { ProfileSection } from './profile-section'
import {
  CliAccessSection,
  AccountDataSection,
  SettingsLayout,
  SettingsSection,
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
          <SettingsSection id="connected-agents" title="Connected agents">
            <TextSkeleton length="medium" />
          </SettingsSection>
          <AccountDataSection />
        </SettingsLayout>
      </div>
    </ApplicationPendingShell>
  )
}
