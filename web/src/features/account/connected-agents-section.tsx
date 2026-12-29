import { useEffect, useState } from 'react'
import { LoaderCircle } from 'lucide-react'
import { toast } from 'sonner'
import type { ConnectedAgentResponse } from '@/api/types.generated'
import { DestructiveActionDialog } from '@/components/destructive-action-dialog'
import { PageErrorAlert } from '@/components/page-error-alert'
import { AbsoluteTimestamp } from '@/components/timestamp'
import { Button } from '@/components/ui/button'
import { resourceErrorMessage, useCachedResource } from '@/lib/use-cached-resource'
import { usePendingActions } from '@/lib/use-pending-actions'
import { loadAgents, setAgentAccess } from '@/routes/-agent-actions'
import { connectedAgentsIdentity, connectedAgentsResource } from './connected-agents-resource'
import { SettingsSection } from './settings-sections'

const load = (signal: AbortSignal) => loadAgents({ signal })

function programOf({ client_id }: ConnectedAgentResponse) {
  return URL.canParse(client_id) ? new URL(client_id).host : client_id.slice(-8)
}

function nameOf({ name }: ConnectedAgentResponse) {
  return name ?? 'Unnamed agent'
}

export function ConnectedAgentsSection({ viewerId }: { viewerId: string }) {
  const identity = connectedAgentsIdentity(viewerId)
  const agents = useCachedResource({
    fallbackError: 'Connected agents are unavailable.', identity, load, resource: connectedAgentsResource,
  })
  const { pending, run } = usePendingActions()
  const [error, setError] = useState<string | null>(null)
  const [confirming, setConfirming] = useState<ConnectedAgentResponse | null>(null)

  useEffect(() => {
    if (connectedAgentsResource.peek(identity)) connectedAgentsResource.invalidate(identity)
  }, [identity])

  function setAccess({ client_id }: ConnectedAgentResponse, allowed: boolean) {
    void run(client_id, async () => {
      setError(null)
      try {
        connectedAgentsResource.write(identity, await setAgentAccess({ data: { client_id, allowed } }))
        toast.success(allowed ? 'Agent allowed again' : 'Agent revoked')
      } catch (error) {
        setError(resourceErrorMessage(error, allowed ? 'Could not allow the agent' : 'Could not revoke the agent'))
        agents.retry()
      }
    })
  }

  return (
    <SettingsSection id="connected-agents" title="Connected agents">
      {error && <PageErrorAlert className="mt-0 mb-4" title="Agent update failed">{error}</PageErrorAlert>}
      {agents.error && (
        <PageErrorAlert className="mt-0 mb-4" title="Could not load connected agents">
          {agents.error} <button className="underline" onClick={agents.retry} type="button">Try again</button>
        </PageErrorAlert>
      )}
      {agents.status === 'loading' && (
        <p className="text-sm text-muted-foreground" role="status">Loading connected agents…</p>
      )}
      {agents.value?.agents.length === 0 && <p className="text-sm text-muted-foreground">No connected agents.</p>}
      <ul className="divide-y divide-border">
        {agents.value?.agents.map((agent) => (
          <li className="flex items-center justify-between gap-3 py-4 first:pt-0 last:pb-0" key={agent.client_id}>
            <div className="min-w-0 space-y-1">
              <div className="flex flex-wrap items-baseline gap-x-2 text-sm font-medium leading-5">
                {nameOf(agent)}
                <span className="font-mono text-xs text-muted-foreground">{programOf(agent)}</span>
              </div>
              <div className="flex flex-wrap gap-x-3 text-[13px] leading-5 text-muted-foreground">
                {agent.revoked && <span>Revoked</span>}
                <AbsoluteTimestamp prefix="Last used " value={agent.last_used_at_unix} />
              </div>
            </div>
            <Button
              aria-label={`${agent.revoked ? 'Allow' : 'Revoke'} ${nameOf(agent)} ${programOf(agent)}${agent.revoked ? ' again' : ''}`}
              aria-disabled={pending.has(agent.client_id)}
              onClick={() => agent.revoked ? setAccess(agent, true) : setConfirming(agent)}
              size="sm"
              type="button"
              variant={agent.revoked ? 'secondary' : 'destructive'}
            >
              {pending.has(agent.client_id) && <LoaderCircle className="animate-spin" />}
              {agent.revoked ? 'Allow again' : 'Revoke'}
            </Button>
          </li>
        ))}
      </ul>
      <DestructiveActionDialog
        confirmLabel="Revoke agent"
        description="This agent will lose access to Scope immediately. The same agent on another device may be listed separately. To use this one again, choose Allow again here."
        onConfirm={() => {
          if (confirming) setAccess(confirming, false)
          setConfirming(null)
        }}
        onOpenChange={(open) => { if (!open) setConfirming(null) }}
        open={confirming !== null}
        pending={false}
        subject={confirming ? `${nameOf(confirming)} · ${programOf(confirming)}` : ''}
        title="Revoke connected agent?"
      />
    </SettingsSection>
  )
}
