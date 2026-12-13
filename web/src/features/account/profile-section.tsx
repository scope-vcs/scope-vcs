import { Button } from '@/components/ui/button'
import { TextSkeleton } from '@/components/ui/skeleton'
import { useAuth, useClerk, useUser } from '@clerk/tanstack-react-start'
import { ArrowRight, Check, LogOut } from 'lucide-react'
import { useEffect, useRef } from 'react'
import { Link } from '@tanstack/react-router'
import { useAccountSession } from './use-account-session'

export function ProfileSection() {
  const clerk = useClerk()
  const { userId } = useAuth()
  const { user: clerkUser } = useUser()
  const session = useAccountSession(userId ?? null)
  const user = session.value?.account?.user ?? null
  const clerkEmail = clerkUser?.primaryEmailAddress
  useRefreshWhenChanged(
    clerkEmail ? `${clerkEmail.emailAddress}\0${clerkEmail.verification.status}` : null,
    session.retry,
  )

  return (
    <section id="profile">
      <h1 className="page-title mb-5">Account settings</h1>
      <div className="flex flex-wrap items-center gap-x-4 gap-y-3">
        <div className="min-w-0 flex-[1_1_12rem]">
          {user ? (
            <>
              <div className="flex flex-wrap items-center gap-x-4 gap-y-1">
                <span className="font-semibold leading-6">@{user.handle}</span>
                <Link className="inline-flex items-center gap-1 text-sm text-success-strong hover:underline" params={{ owner: user.handle }} to="/$owner">
                  Your repositories <ArrowRight aria-hidden className="size-3.5" />
                </Link>
              </div>
              <div className="mt-1 flex flex-wrap items-center gap-x-2 text-sm leading-5 text-muted-foreground">
                <span>{user.email}</span>
                {user.email_verified ? (
                  <span className="inline-flex items-center gap-1 text-xs text-success-strong">
                    <Check aria-hidden className="size-3" />
                    Verified
                  </span>
                ) : (
                  <span className="text-xs text-warning-strong">Not verified</span>
                )}
              </div>
            </>
          ) : session.error ? (
            <p className="text-sm text-muted-foreground">
              {session.error} <button className="underline" onClick={session.retry} type="button">Try again</button>
            </p>
          ) : (
            <>
              <TextSkeleton length="short" />
              <TextSkeleton className="mt-1" length="medium" size="meta" />
            </>
          )}
        </div>
        <div className="flex flex-wrap gap-2 sm:ml-auto">
          <Button onClick={() => clerk.openUserProfile()} size="sm" type="button" variant="secondary">
            Manage sign-in
          </Button>
          <Button
            onClick={() => void clerk.signOut({ redirectUrl: '/' })}
            size="sm"
            type="button"
            variant="secondary"
          >
            <LogOut />
            Sign out
          </Button>
        </div>
      </div>
    </section>
  )
}

function useRefreshWhenChanged(key: string | null, refresh: () => void) {
  const seen = useRef(key)
  useEffect(() => {
    if (key === null || key === seen.current) return
    const changed = seen.current !== null
    seen.current = key
    if (changed) refresh()
  }, [key, refresh])
}
