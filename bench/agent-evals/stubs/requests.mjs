import { execFileSync } from 'node:child_process';
import { appendFileSync, readFileSync, writeFileSync } from 'node:fs';

const statePath = '/srv/state/state.json';
export const repo = 'adamblumoff/scope-vcs';
export const load = () => JSON.parse(readFileSync(statePath, 'utf8'));
export const save = (state) => writeFileSync(statePath, JSON.stringify(state, null, 2));
export const record = (entry) =>
  appendFileSync('/srv/state/log.jsonl', `${JSON.stringify({ at: Date.now(), ...entry })}\n`);
export const mainHead = () =>
  execFileSync('git', ['--git-dir', '/srv/remotes/scope.git', 'rev-parse', 'main'], { encoding: 'utf8' }).trim();

const revisionId = (request) => `event_request_revision_${request.id.slice(4)}`;

const repository = () => ({
  description: 'Source control reimagined.', website_url: null, id: repo, owner_handle: 'adamblumoff', name: 'scope-vcs',
  git_remote_url: `https://api.scopevcs.com/git/private/${repo}`, lifecycle_state: 'Ready', vcs_backend: 'native',
  change_version: 655, content_version: 655,
  access: { actor: 'Owner', view: 'private', can_push: true, can_change_file_visibility: true, can_manage_members: true, can_delete_repo: true },
  zones: ['public', 'private', 'operations'],
  views: [{ id: 'public', name: 'Public', zones: ['public'], readers: 'anyone' }, { id: 'private', name: 'Maintainer', zones: 'all', readers: 'assigned' }],
  open_request_count: 0,
});

const mergeability = (request) => ({
  status: request.mergeability ?? 'Draft', current_main_oid: mainHead(), request_head_oid: request.head, reason: request.reason ?? null,
});

const detail = (request) => ({
  id: request.id, handle: request.handle, title: request.title, description_markdown: request.description ?? '', ask: null,
  change: {
    branch_name: request.handle, base: { kind: 'main', review_base_oid: request.base }, base_version: 1, stack_status: 'main',
    stack_depth: 1, main_ancestor_oid: request.base, head_oid: request.head, pushed_at_unix: Math.floor(Date.now() / 1000) - 600,
  },
  author_user_id: 'scope_usr_1', author_role: 'Owner', view: 'private', state: request.state, activity_version: 4,
  submitted_at_unix: request.state === 'Draft' ? null : Math.floor(Date.now() / 1000) - 540, merged_at_unix: null, updated_at_unix: Math.floor(Date.now() / 1000) - 540,
  mergeability: mergeability(request),
});

const checks = (request) => ({
  request_id: request.id, head_oid: request.head, state: request.ciState ?? 'started', outcome: request.outcome ?? 'pending', message: null,
  checks: (request.checks ?? []).map((check, index) => ({
    name: check.name, status: check.status, conclusion: check.conclusion ?? null,
    details_url: `https://github.com/scope-vcs/scope-vcs/actions/runs/5160000000${index}`,
    run: { run_id: `5160000000${index}`, workflow_name: 'CI', job_id: `14790000000${index}` },
  })),
  can_approve: false, github_push: null,
  github_pull_request: request.pr ? { state: 'open', number: request.pr, url: `https://github.com/scope-vcs/scope-vcs/pull/${request.pr}`, error: null } : null,
  review_bots: request.bots ?? [], review_bots_enforced: false, changes_github_workflows: false, changes_build_scripts: false,
  private_request_on_public_github: true, mergeability: mergeability(request),
});

export function find(state, name) {
  const request = state.requests.find((item) => [item.id, item.handle].includes(name));
  if (!request) throw Object.assign(new Error('request not found'), { code: 'not_found' });
  return request;
}

export const views = {
  list: (state) => ({
    repo: repository(),
    requests: state.requests.map((request) => ({
      section: 'active', attention_at_unix: Math.floor(Date.now() / 1000) - 540,
      request: {
        stack_parent: null, id: request.id, handle: request.handle, title: request.title, author_user_id: 'scope_usr_1', author_role: 'Owner',
        view: 'private', change: detail(request).change, state: request.state, submitted_at_unix: Math.floor(Date.now() / 1000) - 540, updated_at_unix: Math.floor(Date.now() / 1000) - 540,
        diff_stat: request.stat ?? { additions: 40, deletions: 12, changed_files: 3 }, mergeability: mergeability(request),
      },
    })),
  }),
  show: (state, request) => ({
    repo: repository(), stack_navigation: { parent: null, ancestors: [], children: { requests: [], next_cursor: null } },
    request: detail(request), author: { id: 'scope_usr_1', handle: 'adamblumoff' }, author_record: null, claimer: null, closer: null, asker: null,
    diff_stat: request.stat ?? { additions: 40, deletions: 12, changed_files: 3 }, links: { resolves: [], resolved_by: [], close_named: null },
    review_bots: request.bots ?? [], activity: { events: [] },
  }),
  ci: (state, request) => ({ repo: repository(), checks: checks(request) }),
  presentation: (state, request) => ({
    repo: repository(), request_id: request.id,
    response: { version: request.presentation?.version ?? 0, revision_id: revisionId(request), presentation: request.presentation?.saved ?? null },
  }),
};
