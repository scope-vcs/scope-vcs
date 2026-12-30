use clap::{CommandFactory, FromArgMatches, Parser, Subcommand, error::ErrorKind};
use scope_cli::{
    api::{api_url, http_client},
    error::CliError,
    git_credential::run_git_credential,
    login::session_from_cache_or_browser,
    request::{RequestArgs, prepare_request_command, run_request_command},
    visibility::VisibilityArgs,
};
use scope_domain::views::ViewId;
use std::{path::PathBuf, process::ExitCode};

#[derive(Parser)]
#[command(
    name = "scope",
    about = "Work with Scope repositories, requests, and visibility"
)]
#[command(
    after_help = "Start here: scope login, then scope clone owner/repo or scope init --name repo.\nInspect your checkout with scope status. Use --repo owner/repo for remote-only commands."
)]
struct Cli {
    #[arg(long, global = true, help = "Print JSON results")]
    json: bool,
    #[arg(
        long,
        global = true,
        help = "Fail instead of opening a browser or prompting for input"
    )]
    non_interactive: bool,
    #[arg(
        long,
        global = true,
        value_name = "URL",
        help = "Override the Scope API endpoint"
    )]
    api_url: Option<String>,
    #[arg(
        long,
        global = true,
        value_name = "OWNER/REPO",
        help = "Select a repository, including outside a checkout"
    )]
    repo: Option<String>,
    #[command(subcommand)]
    command: CommandKind,
}

#[derive(Subcommand)]
enum CommandKind {
    #[command(about = "Create a Scope repository and configure this Git checkout")]
    Init(InitArgs),
    #[command(about = "Publish the current commit to Scope main with --main")]
    Push(PushArgs),
    #[command(about = "Fetch visible branches and fast-forward the tracked local branch")]
    Pull(PullArgs),
    #[command(about = "Preview, publish, and review file visibility changes")]
    Visibility(VisibilityArgs),
    #[command(about = "List, add, rename, remove, and include repository views")]
    View(scope_cli::view::ViewArgs),
    #[command(
        subcommand,
        about = "Preview and publish personal or shared repository home layouts"
    )]
    Home(scope_cli::home::Command),
    #[command(
        subcommand,
        about = "Explore, preview, and update account and repository themes",
        after_help = "Reads default to your account. Choose a target for preview and writes.
  --account              Your account across Scope
  --repository           Shared with all repository readers
  --personal             Your override in this repository

Use --repo OWNER/REPO outside a checkout. Publish and clear use the version
from show or preview for the same target. Set reads that version for you.

Examples
  scope theme list
  scope theme export > theme.json
  scope theme validate theme.json
  scope theme preview theme.json --account
  scope theme publish theme.json --account --expected-version 3
  scope theme set colors.dark.accent '#80CFFF' --personal
  scope theme show --personal --resolved"
    )]
    Theme(scope_cli::theme::Command),
    #[command(about = "Create, inspect, discuss, and merge named requests")]
    Request(RequestArgs),
    #[command(about = "Clone a Scope repository and configure Git authentication")]
    Clone(CloneArgs),
    #[command(about = "List, add, inspect, sync, and push native multi-view workspaces")]
    Workspace(scope_cli::workspace::WorkspaceArgs),
    #[command(about = "Sign in through a browser, device code, or private exchange file")]
    Login(LoginArgs),
    #[command(about = "Revoke the current session and remove its saved credentials")]
    Logout,
    #[command(about = "Show the signed-in Scope account")]
    Whoami,
    #[command(about = "Explain checkout state, push target, and relevant Scope activity")]
    Status(InspectionArgs),
    #[command(about = "Diagnose Git, authentication, endpoint, and local setup problems")]
    Doctor(InspectionArgs),
    #[command(about = "Print embedded Scope and third-party licenses, including offline")]
    Licenses,
    #[command(about = "Generate shell completions")]
    Completions {
        #[arg(value_enum)]
        shell: clap_complete::Shell,
    },
    #[command(name = "git-credential", hide = true)]
    GitCredential(GitCredentialArgs),
}

#[derive(Parser)]
struct InitArgs {
    #[arg(
        long,
        help = "Repository name; required outside an interactive terminal"
    )]
    name: Option<String>,
}
#[derive(Parser)]
struct PushArgs {
    #[arg(long, help = "Explicitly publish HEAD to remote main")]
    main: bool,
    #[arg(long, help = "Scope Git remote to publish to")]
    remote: Option<String>,
    #[arg(
        long,
        help = "Skip the editor. Publish local visibility edits separately with scope visibility publish."
    )]
    no_review: bool,
}
#[derive(Parser)]
struct PullArgs {
    #[arg(long, help = "Scope Git remote to fetch")]
    remote: Option<String>,
}
#[derive(Parser)]
struct CloneArgs {
    repository: String,
    destination: Option<PathBuf>,
    #[arg(
        long,
        value_parser = scope_cli::view::parse_view_id,
        help = "View to clone (defaults to the view Scope assigns you)"
    )]
    view: Option<ViewId>,
    #[arg(
        long,
        help = "Clone into a native multi-view workspace backed by the shared local store"
    )]
    native: bool,
}
#[derive(Parser)]
struct LoginArgs {
    #[arg(long, conflicts_with_all = ["exchange", "exchange_file"], help = "Use a device code in a terminal without a browser")]
    headless: bool,
    #[arg(long, value_name = "TOKEN", conflicts_with = "exchange_file")]
    exchange: Option<String>,
    #[arg(
        long,
        value_name = "PATH",
        conflicts_with = "exchange",
        help = "Exchange a token from an owner-only regular file"
    )]
    exchange_file: Option<PathBuf>,
}
#[derive(Parser)]
struct GitCredentialArgs {
    operation: String,
}
#[derive(Parser)]
struct InspectionArgs {
    #[arg(long, help = "Scope Git remote to inspect")]
    remote: Option<String>,
    #[arg(long, help = "Inspect local state without contacting Scope")]
    offline: bool,
}

fn main() -> ExitCode {
    let mut arguments = std::env::args_os().skip(1);
    if arguments
        .next()
        .is_some_and(|command| command == scope_dependency_analyzer::ANALYZE_COMMAND)
    {
        return scope_analyzer::command::run(arguments);
    }
    let json_requested = std::env::args_os().any(|arg| arg == "--json");
    let matches = match Cli::command()
        .version(scope_cli::build::version_identity())
        .try_get_matches()
    {
        Ok(matches) => matches,
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            ) =>
        {
            error.exit()
        }
        Err(error) if json_requested => {
            #[expect(clippy::expect_used)]
            let response = serde_json::to_string(&scope_cli::api::ErrorResponse::new(
                scope_cli::api::ErrorCode::BadRequest,
                error.to_string(),
            ))
            .expect("CLI error responses serialize to JSON");
            eprintln!("{response}");
            return ExitCode::from(2);
        }
        Err(error) => error.exit(),
    };
    let cli = match Cli::from_arg_matches(&matches) {
        Ok(cli) => cli,
        Err(error) => error.exit(),
    };
    let json = cli.json;
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            if json {
                #[expect(clippy::expect_used)]
                let response = serde_json::to_string(&scope_cli::error::json_response(&error))
                    .expect("CLI error responses serialize to JSON");
                eprintln!("{response}");
            } else {
                eprintln!("{error:#}");
            }
            ExitCode::from(scope_cli::error::exit_code(&error))
        }
    }
}

fn run(cli: Cli) -> anyhow::Result<()> {
    if matches!(
        &cli.command,
        CommandKind::Init(_)
            | CommandKind::Push(_)
            | CommandKind::Pull(_)
            | CommandKind::Visibility(_)
            | CommandKind::View(_)
            | CommandKind::Clone(CloneArgs { native: false, .. })
    ) {
        scope_cli::git_version::require_supported()?;
    }
    scope_cli::execution::configure(scope_cli::execution::Options {
        json: cli.json,
        non_interactive: cli.non_interactive,
        api_url: cli.api_url,
        repository: cli.repo,
    })?;
    match cli.command {
        CommandKind::Init(args) => scope_cli::init::run(args.name),
        CommandKind::Push(args) => {
            if !args.main {
                return Err(CliError::usage("choose a push destination: use `scope request push` to update a request, or `scope push --main` to publish HEAD to main").into());
            }
            scope_cli::push::run(args.remote.as_deref(), args.no_review)
        }
        CommandKind::Pull(args) => scope_cli::pull::run(args.remote.as_deref()),
        CommandKind::Visibility(args) => scope_cli::visibility::run(args),
        CommandKind::View(args) => scope_cli::view::run(args),
        CommandKind::Home(command) => scope_cli::home::run(command),
        CommandKind::Theme(command) => scope_cli::theme::run(command),
        CommandKind::Request(args) => run_request(args),
        CommandKind::Clone(args) => scope_cli::clone::clone_repo(
            &args.repository,
            args.view.as_ref(),
            args.destination.as_deref(),
            args.native,
        ),
        CommandKind::Workspace(args) => scope_cli::workspace::run(args),
        CommandKind::Login(args) => {
            scope_cli::login::login(args.headless, args.exchange, args.exchange_file.as_deref())
        }
        CommandKind::Logout => scope_cli::login::logout(),
        CommandKind::Whoami => scope_cli::login::whoami(),
        CommandKind::Status(args) => {
            scope_cli::inspection::status(args.remote.as_deref(), args.offline)
        }
        CommandKind::Doctor(args) => {
            scope_cli::inspection::doctor(args.remote.as_deref(), args.offline)
        }
        CommandKind::Licenses => scope_cli::licenses::run(cli.json),
        CommandKind::GitCredential(args) => run_git_credential(&args.operation),
        CommandKind::Completions { shell } => {
            if cli.json {
                return Err(
                    CliError::usage("shell completions are shell source; omit --json").into(),
                );
            }
            clap_complete::generate(shell, &mut Cli::command(), "scope", &mut std::io::stdout());
            Ok(())
        }
    }
}
fn run_request(args: RequestArgs) -> anyhow::Result<()> {
    if let Some(outcome) = args.offline_outcome()? {
        return outcome.render();
    }
    scope_cli::git_version::require_supported()?;
    let command = prepare_request_command(args)?;
    let api_url = api_url()?;
    let client = http_client(&api_url)?;
    let early = command.ask_early(&client, &api_url);
    let session = session_from_cache_or_browser(&client, &api_url)?.answering(early);
    run_request_command(command, session.api())?.render()
}
