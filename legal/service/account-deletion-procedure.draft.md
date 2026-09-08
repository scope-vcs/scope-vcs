# Account deletion procedure

Draft operating procedure, September 7, 2026. Owner: Adam Blumoff.
This is a specification for a manual service, not a tested executable runbook.
The current code has repository deletion and credential revocation operations
but no complete account deletion operation. Do not treat a Clerk user deletion
or a direct deletion from `scope_users` as completion.

## Receive and verify

Record the request, receipt time, applicable response deadline, verified Scope
user ID, Clerk subject, requested scope, and current status in restricted
operational records. Keep those records out of this repository. Verify control
through an authenticated session or a challenge to the account's verified email.
Do not request a password, access token, full repository export, or identity
document by default. Handle authorized representatives and parents according
to the applicable request requirements.

Distinguish account closure, deletion of personal information, a single
repository deletion, and analytics deletion. Confirm destructive scope with the
requester. A request concerning membership in someone else's repository does
not authorize deleting that repository. Offer available exports before deletion
when the requester wants them, without delaying a legally required response.

## Establish the deletion plan

Inventory the account's owned repositories, memberships, invitations by user ID
and email, discussions, requests, ratings, run history, credential records, and
provider identifiers. Include account-owned work still running or queued.

For owned repositories, agree on deletion or an explicitly supported ownership
handoff. Do not invent a transfer by editing foreign keys. For shared repositories,
preserve other people's content and assess personal-information removal or
redaction separately. Git commit author names and emails can remain inside
history even after deleting a Scope profile. Record any exception and its basis.

Identify object references, cleanup jobs, build caches, router/API caches,
provider logs, and applicable backup snapshots. Object deletion must follow
existing reference and repository-incarnation rules. Never delete a shared
bucket, database, PostHog project, or object used by another repository to fulfill
an individual request.

## Stop access and new collection

Before removing identity mappings, record the minimal identifiers needed to
finish provider cleanup. Stop new optional analytics for the account and block
new writes or account recreation during deletion. Revoke Scope CLI sessions,
pending login/exchange grants, applicable Git/first-push credentials, and Clerk
sessions. Coordinate already-issued authentication tokens and caches so they
cannot recreate the account or retain access. Cancel or drain account-owned
work as appropriate without canceling unrelated users' work.

These account-wide controls need implementation and verification. Pausing
browser capture alone does not stop API analytics or CLI access. A Clerk
dashboard action does not revoke Scope's independently stored CLI sessions.

## Remove active data and track providers

Use Scope's repository deletion behavior for repositories approved for removal.
Track storage and source-object cleanup to completion, including retries and
shared-reference exclusions. Remove or redact the remaining account data through
a reviewed account-domain operation with explicit effects, transaction boundaries,
and resumable progress. It must cover identity mappings, user records, credential
records, memberships, invitations, ratings, and references in shared history.

Delete the correct Clerk end user in the correct production instance and verify
that sign-in and session access have ended. Confirm individual-user backup and
log treatment with Clerk; its contract-termination deletion period is not evidence
of this workflow's timing.

For PostHog, use the Scope internal user ID and any linked distinct IDs. Scope
does not send the account email as an analytics property, so email lookup alone
is insufficient. The API sends events without creating person profiles; absence
of a person record therefore does not prove absence of events. Use a supported
event-deletion path for those IDs, request deletion of associated events, and
verify asynchronous completion. Include recordings if historical configuration
ever enabled them. A browser opt-out is not historical event deletion.

For operational logs, caches, and support email, remove attributable information
where supported and required. Record necessary retention exceptions and expiry.
For backups, record affected copies and their actual expiry or approved removal.
Do not mark a backup with no expiry as automatically expiring. Keep deletion
records sufficient to reapply completed deletions after a restore, before
reopening the restored service to users.

## Verify and close

Before offering this process publicly, rehearse it with disposable accounts in
an isolated environment. Verify revoked web/CLI/Git access, no account recreation,
no new analytics, database cleanup, object cleanup, provider deletion, and
preservation of another user's shared repository and objects. Simulate a provider
failure, retry, and restore so interrupted work resumes without deleting new
repositories that reuse a name.

For each real request, record completion evidence per system. Tell the requester
what was removed, what remains, why, and any further steps or applicable appeal
route. Do not describe a request as fully erased while provider deletion or
backup handling is pending. Retain only the minimal request/compliance record
needed, with a defined review or expiry date.

## Under-13 reports

Promptly investigate credible reports that an account belongs to a child under
13. Establish the relevant facts without collecting unnecessary new personal
information. When under-13 use is established, stop further collection and
access, and handle the child's information through the required deletion process.
Escalate uncertain legal obligations promptly. A parent-permission clause for
older minors is not a substitute for COPPA requirements for children under 13.

Provider and legal references are in [the review notes](service-policy-review.md).
