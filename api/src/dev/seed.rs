#[path = "seed/asked_requests.rs"]
mod asked_requests;
#[path = "seed/dependency_repositories.rs"]
mod dependency_repositories;
#[path = "seed/relay.rs"]
mod relay;
#[path = "seed/relay_media.rs"]
mod relay_media;
#[path = "seed/relay_presentations.rs"]
mod relay_presentations;
#[path = "seed/request_discussion_gallery.rs"]
mod request_discussion_gallery;
#[path = "seed/request_revisions.rs"]
mod request_revisions;
#[cfg(test)]
#[path = "seed/tests.rs"]
mod tests;

use crate::{
    error::ApiError,
    seed_user::{DevSeedUser, seed_user_account},
    state::AppState,
    vcs::seed::{self as native, SeedBase, SeedCommit, SeedFiles},
};
use request_revisions::{BOUNDED_RETRY_REVISIONS, Revised, RevisionSpec};
use scope_domain::{
    account::UserAccount,
    policy::{LabelRule, ScopePath},
    repo_config::RepoConfigFileRule,
    repository::collaboration::{RepositoryMember, RepositoryMemberPermissions},
    repository::{RepoLifecycleState, Repository, VcsBackend},
    requests::{
        EditRequestIdentityInput, Request, RequestActor, StartRequestFacts, StartRequestInput,
        edit_request_identity, request_actor_role, start_request,
    },
    views::{ViewId, Views, ZoneId},
};
use scope_postgres::db::CatalogFixture;
use std::collections::BTreeMap;

const SEEDED_AT_UNIX: i64 = 1_700_000_000;
const CONTRIBUTOR_ID: &str = "scope_usr_dev_contributor";
const MAINTAINER_ID: &str = "scope_usr_dev_maintainer";

fn seed_commit<'a>(id: &'a str, message: &'a str, offset: i64) -> SeedCommit<'a> {
    SeedCommit {
        id,
        message,
        occurred_at_unix: SEEDED_AT_UNIX + offset,
    }
}

fn full_view() -> ViewId {
    Views::builtin().full().clone()
}

fn full_zone() -> ZoneId {
    Views::builtin().full_only_zone().clone()
}

fn open_zone() -> Result<ZoneId, ApiError> {
    let views = Views::builtin();
    views
        .anyone()
        .and_then(|open| views.view_zones(open).into_iter().next())
        .ok_or_else(|| ApiError::internal_message("built-in views have no open zone"))
}

fn open_view() -> Result<ViewId, ApiError> {
    Views::builtin()
        .anyone()
        .cloned()
        .ok_or_else(|| ApiError::internal_message("built-in views have no open view"))
}

const PUBLIC_DEMO_README_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>Scope public demo</title>
  <style>
    :root {
      color-scheme: light dark;
      font-family: Inter, ui-sans-serif, system-ui, sans-serif;
      color: #17201d;
      background: #f4f1e9;
    }

    * { box-sizing: border-box; }

    body {
      margin: 0;
      min-height: 100vh;
      background:
        radial-gradient(circle at top right, rgba(76, 115, 93, .2), transparent 42rem),
        #f4f1e9;
    }

    main {
      width: min(100% - 2rem, 62rem);
      margin-inline: auto;
      padding: clamp(4rem, 10vw, 8rem) 0;
    }

    .eyebrow {
      margin: 0 0 1rem;
      color: #4c735d;
      font-size: .75rem;
      font-weight: 700;
      letter-spacing: .16em;
      text-transform: uppercase;
    }

    h1 {
      max-width: 12ch;
      margin: 0;
      font-family: Georgia, serif;
      font-size: clamp(3.25rem, 10vw, 7.5rem);
      font-weight: 500;
      letter-spacing: -.055em;
      line-height: .9;
    }

    .intro {
      max-width: 42rem;
      margin: 2rem 0 0;
      color: #4d5a55;
      font-size: clamp(1rem, 2vw, 1.25rem);
      line-height: 1.7;
    }

    .details {
      display: grid;
      grid-template-columns: repeat(3, 1fr);
      gap: 1.5rem;
      margin-top: clamp(4rem, 9vw, 7rem);
      padding-top: 1.5rem;
      border-top: 1px solid rgba(23, 32, 29, .22);
    }

    .details p { margin: .45rem 0 0; line-height: 1.5; }
    .details strong { font-size: .8rem; letter-spacing: .04em; text-transform: uppercase; }
    code { font: .9em ui-monospace, SFMono-Regular, Consolas, monospace; }

    @media (max-width: 40rem) {
      .details { grid-template-columns: 1fr; }
    }

    @media (prefers-color-scheme: dark) {
      :root { color: #e7ece8; background: #111614; }
      body {
        background:
          radial-gradient(circle at top right, rgba(116, 170, 139, .16), transparent 36rem),
          #111614;
      }
      .eyebrow { color: #8fc5a6; }
      .intro { color: #aebbb4; }
      .details { border-color: rgba(231, 236, 232, .2); }
    }
  </style>
</head>
<body>
  <main>
    <p class="eyebrow">Scope public demo</p>
    <h1>Public by design.</h1>
    <p class="intro">
      A repository can publish a clear, expressive front door without exposing the work that
      belongs behind it. This page is the committed <code>README.html</code>, rendered as-is.
    </p>
    <section class="details" aria-label="Repository details">
      <div>
        <strong>Visible</strong>
        <p>The homepage and a tiny TypeScript example.</p>
      </div>
      <div>
        <strong>Private</strong>
        <p>Internal planning stays out of the public projection.</p>
      </div>
      <div>
        <strong>Portable</strong>
        <p>No build, scripts, SDK, or remote assets required.</p>
      </div>
    </section>
  </main>
</body>
</html>
"#;
const PUBLIC_DEMO_APP: &str =
    "export function greet(name: string) {\n  return `hello ${name}`\n}\n";
const PUBLIC_DEMO_PLAN: &str =
    "# Internal Plan\n\nPrivate content stays out of public projections.\n";
const UPDATE_DEMO_INITIAL_README: &str = "# Update Demo\n\nThis repository has a clean published baseline.\n\n[Read the release guide](docs/release.md).\n";
const UPDATE_DEMO_RELEASE_GUIDE: &str =
    "# Release flow\n\nDocument the release before publishing the next version.\n";
const UPDATE_DEMO_INTERNAL_NOTES: &str =
    "# Internal notes\n\nOnly repository maintainers can read this file.\n";
const UPDATE_DEMO_RETRY_HELPER: &str =
    "export function retryDelay(attempt: number) {\n  return Math.min(attempt * 250, 2000)\n}\n";
const UPDATE_DEMO_TROUBLESHOOTING: &str =
    "# Troubleshooting\n\nExplain how to recover when the remote is unavailable.\n";
const UPDATE_DEMO_CLI_EXPERIMENT: &str =
    "experimental output: checking repository state before push\n";
const UPDATE_DEMO_QUEUE_DRAFT: &str =
    "# Request queue copy\n\nTighten the language before asking for review.\n";
const UPDATE_DEMO_CACHE_NOTE: &str =
    "# Cache note\n\nRecord the tradeoff without changing repository behavior.\n";
const UPDATE_DEMO_CSV_EXPORT: &str = "export function toCsv(columns: string[], rows: string[][]) {\n  return [columns, ...rows].map((row) => row.join(',')).join('\\n')\n}\n";

fn add_maintainer(repo: &mut Repository, joined: u64) {
    repo.collaboration.members.push(RepositoryMember {
        repo_id: repo.record.id.clone(),
        user_id: MAINTAINER_ID.to_string(),
        permissions: RepositoryMemberPermissions {
            can_push: true,
            can_change_file_visibility: true,
            view: full_view(),
        },
        created_at_unix: joined,
        updated_at_unix: joined,
    });
}

pub(crate) async fn seed(
    state: &AppState,
    seed_user: DevSeedUser,
    showcase: bool,
) -> Result<(), ApiError> {
    let owner = seed_user_account(seed_user);
    if relay::already_seeded(state, &owner, showcase).await? {
        return Ok(());
    }
    let mut catalog = seed_catalog(&owner);
    if showcase {
        relay::seed(state, catalog, &owner).await?;
        relay_media::seed(state, &owner).await?;
        return relay_presentations::seed(state, &owner).await;
    }
    let public_demo = repo(&owner, "public-demo")?;
    let mut update_demo = repo(&owner, "update-demo")?;
    add_maintainer(&mut update_demo, 1_800_000_000);
    let dependencies = dependency_repositories::REPOSITORIES
        .iter()
        .map(|fixture| Ok((repo(&owner, fixture.name)?, fixture)))
        .collect::<Result<Vec<_>, ApiError>>()?;
    let repos = [&public_demo, &update_demo];
    for repo in repos
        .into_iter()
        .chain(dependencies.iter().map(|(repo, _)| repo))
    {
        catalog
            .repositories
            .insert(repo.record.id.clone(), repo.clone());
    }
    let repositories = catalog.repositories.clone();
    let admin = state.metadata.admin();
    admin.replace_catalog_for_seed(catalog).await?;
    let public_files = [
        ("/README.html", PUBLIC_DEMO_README_HTML),
        ("/src/app.ts", PUBLIC_DEMO_APP),
        ("/internal/plan.md", PUBLIC_DEMO_PLAN),
    ];
    let public_commit = seed_commit("dev-public-1", "Seed public demo", 0);
    native::commit_main(state, &public_demo, public_commit, &public_files).await?;
    for (repo, fixture) in &dependencies {
        let (id, message) = (
            format!("dev-{}-1", fixture.name),
            format!("Seed {}", fixture.name),
        );
        native::commit_main(state, repo, seed_commit(&id, &message, 0), fixture.files).await?;
    }
    let mut requests = CatalogFixture {
        repositories,
        ..CatalogFixture::default()
    };
    seed_update_demo(state, &mut requests, &owner, &update_demo).await?;
    save_requests(state, requests).await?;
    request_discussion_gallery::seed_request_discussion_gallery(&state.metadata, 1_800_000_120)
        .await
}

async fn save_requests(state: &AppState, requests: CatalogFixture) -> Result<(), ApiError> {
    let admin = state.metadata.admin();
    let uploads = requests.native_request_uploads.values();
    let slabs = uploads
        .flat_map(|upload| upload.slabs.clone())
        .collect::<Vec<_>>();
    if let Err(error) = admin.extend_catalog_for_seed(requests).await {
        native::discard(state, &slabs, &error).await;
        return Err(error.into());
    }
    Ok(())
}

pub(crate) fn actor_account(seed_user: DevSeedUser, handle: &str) -> Option<UserAccount> {
    let owner = seed_user_account(seed_user);
    if owner.handle == handle {
        return Some(owner);
    }
    collaborators()
        .into_iter()
        .find(|actor| actor.handle == handle)
}

fn seed_catalog(owner: &UserAccount) -> CatalogFixture {
    let mut catalog = CatalogFixture::default();
    for user in std::iter::once(owner.clone()).chain(collaborators()) {
        catalog.users.insert(user.id.clone(), user);
    }
    catalog
}

fn collaborators() -> [UserAccount; 2] {
    let user = |id: &str, handle: &str, email: &str| UserAccount {
        id: id.to_string(),
        handle: handle.to_string(),
        email: email.to_string(),
        email_verified: true,
    };
    [
        user(
            CONTRIBUTOR_ID,
            "river-contributor",
            "river.contributor+clerk_test@example.com",
        ),
        user(
            MAINTAINER_ID,
            "maya-maintainer",
            "maya.maintainer+clerk_test@example.com",
        ),
    ]
}

fn repo(owner: &UserAccount, name: &str) -> Result<Repository, ApiError> {
    let incarnation = format!(
        "repoi_seed_{}",
        scope_domain::repository::repo_id(&owner.handle, name)
    );
    let mut repo = Repository::new(owner, name, open_zone()?, incarnation)
        .map_err(|error| ApiError::internal_message(error.to_string()))?;
    let rule = LabelRule {
        path: ScopePath::parse("/internal").map_err(ApiError::internal)?,
        zone: full_zone(),
    };
    repo.policy
        .add_rule(rule, repo.repo_config.views())
        .map_err(ApiError::internal)?;
    repo.repo_config.files.rules.push(RepoConfigFileRule {
        path: "/internal/**".to_string(),
        zone: full_zone(),
    });
    repo.record.lifecycle_state = RepoLifecycleState::Ready;
    repo.record.vcs_backend = VcsBackend::Native;
    Ok(repo)
}

async fn seed_update_demo(
    state: &AppState,
    catalog: &mut CatalogFixture,
    owner: &UserAccount,
    repo: &Repository,
) -> Result<(), ApiError> {
    let (full, public) = (full_view(), open_view()?);
    let initial_files = [
        ("/README.md", UPDATE_DEMO_INITIAL_README),
        ("/internal/notes.md", UPDATE_DEMO_INTERNAL_NOTES),
    ];
    let initial_commit = seed_commit("dev-update-1", "Seed update demo", 0);
    native::commit_main(state, repo, initial_commit, &initial_files).await?;
    let initial = native::main_base(state, repo, &full).await?;
    let release: &'static SeedFiles<'static> = &[("/docs/release.md", UPDATE_DEMO_RELEASE_GUIDE)];
    let release_commit = seed_commit("dev-update-2", "Document release flow", 10);
    native::commit_main(state, repo, release_commit, release).await?;
    let main = native::main_base(state, repo, &full).await?;
    let public_main = native::main_base(state, repo, &public).await?;
    let requests = [
        SeedRequest {
            files: &[("/docs/request-queue.md", UPDATE_DEMO_QUEUE_DRAFT)],
            description_markdown: Some("A private working draft for the request author."),
            outcome: SeedRequestOutcome::Draft,
            now_unix: 1_800_000_050,
            ..SeedRequest::new(
                "req_demo_working",
                "request-queue-copy",
                "Tighten request queue copy",
                &public,
                &public_main,
            )
        },
        SeedRequest {
            files: &[("/src/retry.ts", UPDATE_DEMO_RETRY_HELPER)],
            description_markdown: Some(concat!(
                "This request adds bounded retry timing to the remote client.\n\n",
                "The implementation caps exponential backoff at two seconds and keeps the ",
                "helper small enough to reuse from fetch and push paths. Please focus review ",
                "on the cap, jitter behavior, and whether the exported API communicates units."
            )),
            revisions: BOUNDED_RETRY_REVISIONS,
            now_unix: 1_800_000_100,
            ..SeedRequest::new(
                "req_demo_ready",
                "bounded-retry-timing",
                "Add bounded retry timing",
                &public,
                &public_main,
            )
        },
        SeedRequest {
            files: &[("/docs/troubleshooting.md", UPDATE_DEMO_TROUBLESHOOTING)],
            now_unix: 1_800_000_200,
            ..SeedRequest::new(
                "req_demo_held",
                "remote-troubleshooting",
                "Add remote troubleshooting",
                &full,
                &main,
            )
        },
        SeedRequest {
            files: release,
            outcome: SeedRequestOutcome::Merged {
                main_oid: main.main_oid.clone(),
            },
            now_unix: 1_800_000_300,
            ..SeedRequest::new(
                "req_demo_accepted",
                "document-release-flow",
                "Document the release flow",
                &full,
                &initial,
            )
        },
        SeedRequest {
            files: &[("/experiments/cli-output.txt", UPDATE_DEMO_CLI_EXPERIMENT)],
            outcome: SeedRequestOutcome::Closed,
            now_unix: 1_800_000_400,
            ..SeedRequest::new(
                "req_demo_rejected",
                "verbose-cli-output",
                "Try verbose CLI output",
                &full,
                &main,
            )
        },
        SeedRequest {
            files: &[("/docs/cache-note.md", UPDATE_DEMO_CACHE_NOTE)],
            description_markdown: Some("A public request kept as closed history."),
            outcome: SeedRequestOutcome::Closed,
            now_unix: 1_800_000_500,
            ..SeedRequest::new(
                "req_demo_neutral",
                "cache-observability-note",
                "Document the cache tradeoff",
                &public,
                &public_main,
            )
        },
    ];
    for request in requests {
        seed_request(state, catalog, (&owner.id, repo), request).await?;
    }
    let draft_files = [("/src/export.ts", UPDATE_DEMO_CSV_EXPORT)];
    let draft = native::request_revision(
        state,
        repo,
        ("req_demo_asked_draft", &public),
        &public_main,
        (&draft_files, "Write the CSV header row"),
    )
    .await?;
    let asked = asked_requests::SeedAskedRequests { public_main, draft };
    asked_requests::seed(catalog, owner, &repo.record.id, asked)
}

struct SeedRequest {
    id: &'static str,
    name: &'static str,
    title: &'static str,
    view: ViewId,
    base: SeedBase,
    files: &'static SeedFiles<'static>,
    description_markdown: Option<&'static str>,
    revisions: &'static [RevisionSpec],
    outcome: SeedRequestOutcome,
    now_unix: u64,
}

impl SeedRequest {
    fn new(
        id: &'static str,
        name: &'static str,
        title: &'static str,
        view: &ViewId,
        base: &SeedBase,
    ) -> Self {
        Self {
            id,
            name,
            title,
            view: view.clone(),
            base: base.clone(),
            files: &[],
            description_markdown: None,
            revisions: &[],
            outcome: SeedRequestOutcome::Open,
            now_unix: 0,
        }
    }
}

enum SeedRequestOutcome {
    Draft,
    Open,
    Merged { main_oid: String },
    Closed,
}

async fn revise(
    state: &AppState,
    catalog: &mut CatalogFixture,
    (repo, actor, actor_user_id): (&Repository, RequestActor<'_>, &str),
    (request, base): (Request, &SeedBase),
    (files, revised): (&BTreeMap<&str, &str>, Revised<'_>),
) -> Result<Request, ApiError> {
    let files = files
        .iter()
        .map(|(path, content)| (*path, *content))
        .collect::<Vec<_>>();
    let target = (request.id.as_str(), &request.view);
    let change = (files.as_slice(), revised.note);
    let native = native::request_revision(state, repo, target, base, change).await?;
    let author = (request, actor_user_id);
    request_revisions::record(catalog, actor, author, (base, native), revised)
}

async fn seed_request(
    state: &AppState,
    catalog: &mut CatalogFixture,
    (author_id, repo): (&str, &Repository),
    request: SeedRequest,
) -> Result<(), ApiError> {
    let SeedRequest {
        id,
        name,
        title,
        view,
        base,
        files,
        description_markdown,
        revisions,
        outcome,
        now_unix,
    } = request;
    let repo_id = repo.record.id.as_str();
    let views = Views::builtin();
    let access = repo.access_for_user_id(author_id);
    let started = start_request(
        StartRequestFacts {
            stack_depth: base.stack_depth,
            request_id_exists: catalog.requests.contains_key(id),
            request_name_exists: catalog
                .requests
                .values()
                .any(|request| request.repo_id == repo_id && request.branch_name() == Some(name)),
            public_working_request_count: 0,
        },
        StartRequestInput {
            base: base.review.clone(),
            id: id.to_string(),
            repo_id: repo_id.to_string(),
            author_user_id: author_id.to_string(),
            name: name.to_string(),
            title: Some(title.to_string()),
            description_markdown: None,
            author_role: request_actor_role(access.clone()),
            author_view: access.required_reader_view()?.clone(),
            view,
            main_ancestor_oid: base.main_oid.clone(),
            event_id: format!("event_{id}_started"),
            now_unix,
        },
        &views,
    )?;
    catalog
        .request_events
        .insert(started.event.id.clone(), started.event);
    let actor = RequestActor {
        access: &access,
        is_invitee: false,
        views: &views,
    };
    let author = (repo, actor, author_id);
    let mut tree = files.iter().copied().collect::<BTreeMap<_, _>>();
    let uploaded = Revised {
        event_id: format!("event_{id}_uploaded"),
        note: title,
        now_unix: now_unix + 1,
    };
    let mut request = revise(
        state,
        catalog,
        author,
        (started.request, &base),
        (&tree, uploaded),
    )
    .await?;
    if let Some(description_markdown) = description_markdown {
        let event_id = format!("event_{id}_identity_edited");
        let mutation = edit_request_identity(
            request,
            actor,
            catalog.request_events.contains_key(&event_id),
            EditRequestIdentityInput {
                request_id: id.to_string(),
                actor_user_id: author_id.to_string(),
                event_id,
                title: None,
                description_markdown: Some(description_markdown.to_string()),
                expected_description_markdown: None,
                now_unix: now_unix + 2,
            },
        )?;
        request = mutation.request;
        catalog
            .request_events
            .insert(mutation.event.id.clone(), mutation.event);
    }
    let mut lifecycle_at_unix = now_unix + 2;
    for (index, revision) in (0_u64..).zip(revisions) {
        tree.extend(revision.files.iter().copied());
        let revised = Revised {
            event_id: format!("event_{id}_revision_{}", index + 1),
            note: revision.note,
            now_unix: now_unix + 3 + index,
        };
        let step = (&tree, revised);
        request = revise(state, catalog, author, (request, &base), step).await?;
        lifecycle_at_unix = now_unix + 4 + index;
    }
    let request = finish(
        request,
        &repo.record.owner_user_id,
        outcome,
        lifecycle_at_unix,
    )?;
    catalog.requests.insert(request.id.clone(), request);
    Ok(())
}

fn finish(
    request: Request,
    owner_id: &str,
    outcome: SeedRequestOutcome,
    lifecycle_at_unix: u64,
) -> Result<Request, ApiError> {
    let head_oid = request.change()?.head_oid.clone();
    let mut stored = request.stored();
    if !matches!(outcome, SeedRequestOutcome::Draft) {
        stored.lifecycle.submitted_at_unix = Some(lifecycle_at_unix);
    }
    stored.updated_at_unix = lifecycle_at_unix;
    let ended_at_unix = Some(lifecycle_at_unix + 1);
    match outcome {
        SeedRequestOutcome::Draft | SeedRequestOutcome::Open => {}
        SeedRequestOutcome::Merged { main_oid } => {
            stored.lifecycle.merged_at_unix = ended_at_unix;
            stored.lifecycle.merged_by_user_id = Some(owner_id.to_string());
            stored.lifecycle.merged_head_oid = Some(head_oid);
            stored.lifecycle.merged_main_oid = Some(main_oid);
            stored.updated_at_unix = lifecycle_at_unix + 1;
        }
        SeedRequestOutcome::Closed => {
            stored.lifecycle.closed_at_unix = ended_at_unix;
            stored.lifecycle.closed_by_user_id = Some(owner_id.to_string());
            stored.updated_at_unix = lifecycle_at_unix + 1;
        }
    }
    Ok(Request::restore(stored)?)
}
