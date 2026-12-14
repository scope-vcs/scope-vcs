import { TextSkeleton } from '@/components/ui/skeleton'
import { ApplicationPendingShell } from '@/components/application-pending-shell'
import { Button } from '@/components/ui/button'
import { Plus } from 'lucide-react'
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
          <CliAccessSection
            action={(
              <Button disabled size="sm" type="button" variant="secondary">
                <Plus />
                <span>New login command</span>
              </Button>
            )}
          >
            <TextSkeleton length="medium" />
          </CliAccessSection>
          <ThemeSection />
          <AccountDataSection />
        </SettingsLayout>
      </div>
    </ApplicationPendingShell>
  )
}
