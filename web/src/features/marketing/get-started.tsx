import { DoorOpen, Download, Link2 } from 'lucide-react'
import { SignUp } from './opening'

const steps = [
  { icon: Download, title: 'Bring your project', text: 'Create an account, then import from GitHub or upload from your computer with Git. Everything arrives private.' },
  { icon: DoorOpen, title: 'Choose what to open', text: 'Pick the folders everyone can see, the ones for your team, and the ones that stay private. Check each view before you publish.' },
  { icon: Link2, title: 'Share the link', text: 'People can read what you opened and suggest changes. You decide what goes in.' },
]

export function GetStarted() {
  return (
    <section aria-labelledby="get-started" className="py-20 sm:py-28">
      <h2 id="get-started">Use it for your own project</h2>
      <ol className="mt-10 grid gap-8 md:grid-cols-3 md:gap-10">
        {steps.map(({ icon: Icon, title, text }) => (
          <li className="border-t pt-5" key={title}>
            <Icon aria-hidden className="size-6 text-success-strong" />
            <h3 className="mt-4 text-lg font-semibold tracking-tight">{title}</h3>
            <p className="mt-2 text-pretty text-muted-foreground">{text}</p>
          </li>
        ))}
      </ol>
      <div className="mt-10"><SignUp primary /></div>
    </section>
  )
}
