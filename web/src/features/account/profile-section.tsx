import { Button } from '@/components/ui/button'
import { BlockSkeleton, TextSkeleton } from '@/components/ui/skeleton'
import { useAuth, useClerk, useUser } from '@clerk/tanstack-react-start'
import { Check, ChevronRight, LogOut } from 'lucide-react'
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
      <h1 className="mb-5 text-3xl font-semibold tracking-tight sm:text-4xl">Account settings</h1>
      <div className="flex flex-wrap items-center gap-x-4 gap-y-3">
        {clerkUser ? (
          <img alt="" className="size-11 shrink-0 rounded-full bg-muted" src={clerkUser.imageUrl} />
        ) : (
          <BlockSkeleton className="size-11 shrink-0 rounded-full" />
        )}
        <div className="min-w-0 flex-[1_1_14rem]">
          {user ? (
            <>
              <div className="font-semibold leading-6">@{user.handle}</div>
              <div className="flex flex-wrap items-center gap-x-2 text-sm leading-5 text-muted-foreground">
                <span>{user.email}</span>
                {user.email_verified ? (
                  <span className="inline-flex items-center gap-1 text-xs text-success">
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
        <div className="flex gap-2 sm:ml-auto">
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
      {user && (
        <Link
          className="mt-5 flex items-center justify-between gap-3 border-y border-border py-4 hover:bg-muted"
          params={{ owner: user.handle }}
          to="/$owner"
        >
          <span className="text-sm font-medium">
            Repository access
            <span className="mt-1 block text-[13px] font-normal text-muted-foreground">
              Choose a repository to manage views and members in its settings.
            </span>
          </span>
          <ChevronRight aria-hidden className="size-4 shrink-0" />
        </Link>
      )}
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
