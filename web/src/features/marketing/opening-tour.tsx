import { Button } from '@/components/ui/button'
import { folders } from '@/features/onboarding/sample-project'
import type { CSSProperties } from 'react'

export const doorNames: Record<string, string> = { server: 'Core app', docs: 'Guides', sdk: 'Plug\u2011ins', cli: 'Setup tool', billing: 'Payments' }

type TourStop = {
  name: string
  title: string
  text: string
  open?: readonly string[]
  visitor: string
  door: number
  side: 'left' | 'right' | 'below'
  fix?: boolean
}

const everyone = ['docs', 'sdk', 'cli']
const team = [...everyone, 'server']

export const tour: readonly TourStop[] = [
  {
    name: 'Meet Orbit', title: 'Take Orbit, a booking app.', visitor: 'sdk', door: 2, side: 'below',
    text: 'Their whole project lives on Scope, and each door is one of its folders. Everything was private when they brought it in. Then they chose what to share.',
  },
  {
    name: 'Guides', title: 'The guides are open to everyone.', visitor: 'docs', open: everyone, door: 1, side: 'right',
    text: 'Orbit’s customers look things up here every day. Anyone can read these files or download a copy, with no account.',
  },
  {
    name: 'Plug-ins and setup', title: 'So are the plug\u2011ins and setup tool.', visitor: 'sdk', open: everyone, door: 2.5, side: 'left',
    text: 'Customers use these to connect Orbit to their own tools. They can see exactly how each one works before they rely on it.',
  },
  {
    name: 'Core app', title: 'The core app is for the team.', visitor: 'sdk', open: team, door: 0, side: 'right',
    text: 'Orbit invites the people who work on it. Everyone else sees the open folders, and this one isn’t listed.',
  },
  {
    name: 'Payments', title: 'Payments stays private.', visitor: 'sdk', open: team, door: 4, side: 'left',
    text: 'Only people with full access can see it. It still lives in the same project, so there’s no separate public copy to keep up to date.',
  },
  {
    name: 'A customer’s fix', title: 'Anyone can suggest a fix.', visitor: 'docs', open: everyone, door: 1, side: 'right', fix: true,
    text: 'Alex, a customer, got stuck on a step in the guides and rewrote it. Nothing changes until Orbit accepts.',
  },
]

export function OpeningTour({ accepted, onAccept }: { accepted: boolean; onAccept: () => void }) {
  return tour.map(({ name, title, text, open, door, side, fix }) => (
    <section className="tour-stop" data-side={side} data-stop key={name} style={{ '--door': door } as CSSProperties}>
      <div aria-hidden className="opening-gate tour-gate">
        {folders.map(path => <div className="opening-door" data-open={!!open?.includes(path)} key={path}><span>{doorNames[path]}</span></div>)}
      </div>
      <div className="tour-text">
        <h2>{title}</h2>
        <p>{text}</p>
        {fix && (
          <div className="overflow-hidden rounded-lg border bg-card text-sm">
            <p className="px-4 py-3 font-medium">Alex’s change to the guides</p>
            <del className="block bg-danger-soft px-4 py-2 text-danger-strong no-underline">Before: “Click the button to continue.”</del>
            <ins className="block bg-success-soft px-4 py-2 text-success-strong no-underline">After: “Click Save to continue.”</ins>
            <div className="flex flex-wrap items-center gap-3 px-4 py-3">
              <Button onClick={onAccept} type="button" variant="secondary">{accepted ? 'Undo' : 'Accept the change'}</Button>
              <span className="text-success-strong" role="status">{accepted && 'Everyone sees the new guide.'}</span>
            </div>
          </div>
        )}
      </div>
    </section>
  ))
}
