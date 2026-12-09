use super::*;
use args::RequestRestackArgs;

pub(super) fn run(
    repo: &GitRepo,
    api: ApiSession<'_>,
    args: RequestRestackArgs,
) -> anyhow::Result<RequestCommandOutcome> {
    if args.continue_rebase || args.abort {
        let branch = super::native_git::restacking_branch(repo)?
            .ok_or_else(|| crate::error::CliError::usage("there is no restack in progress"))?;
        return super::native_git::resume(repo, api, args.remote.as_deref(), branch, args.abort);
    }
    ensure_clean_working_tree(repo, "scope request restack")?;
    let branch = current_branch(repo).map_err(|_| {
        crate::error::CliError::usage("restack requires an attached request branch")
    })?;
    let context = load_context(Some(repo), api, args.remote.as_deref())?;
    local::require_git_remote(&context)?;
    super::native_git::restack(repo, api, context, branch, args.onto)
}
