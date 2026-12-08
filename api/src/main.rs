use anyhow::Context;
use api::{AppState, RuntimeRole, router, worker_router};
use scope_service_runtime::{init_telemetry, shutdown_signal};
use std::{
    ffi::OsStr,
    net::{Ipv6Addr, SocketAddr},
    process::ExitCode,
};

const BACKFILL_USAGE: &str = r#"usage: scope-vcs backfill-native <owner>/<repo> [--dry-run]

Copies a ready Git repository's main tree into native Scope VCS and switches it to the
native backend. --dry-run reads and classifies every file without writing anything.
Needs the API runtime environment (database, object storage, VCS keys) and
SCOPE_NATIVE_VCS enabled for a real run. Prints a JSON report on success."#;

#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

fn main() -> anyhow::Result<ExitCode> {
    if let Some(code) = scope_dependency_analyzer::run_requested_analysis(std::env::args_os()) {
        return Ok(code);
    }
    if std::env::args_os().nth(1).as_deref() == Some(OsStr::new("backfill-native")) {
        return backfill_native(std::env::args().skip(2).collect()).map(|()| ExitCode::SUCCESS);
    }
    scope_git_process::install_pid1_reaper_if_needed()?;
    let telemetry = init_telemetry("api", "api=info,scope_postgres=info")?;
    let result = run();
    telemetry.shutdown();
    result.map(|()| ExitCode::SUCCESS)
}

#[tokio::main]
async fn run() -> anyhow::Result<()> {
    let port = scope_service_runtime::port_from_env(8080);
    let addr = SocketAddr::from((Ipv6Addr::UNSPECIFIED, port));
    let role = RuntimeRole::from_env()?;
    let state = app_state_from_env(role).await?;

    serve(addr, state, role).await
}

#[tokio::main]
async fn backfill_native(args: Vec<String>) -> anyhow::Result<()> {
    let (target, dry_run) = match args.as_slice() {
        [target] if target != "--dry-run" => (target, false),
        [target, flag] | [flag, target] if flag == "--dry-run" && target != "--dry-run" => {
            (target, true)
        }
        _ => anyhow::bail!(BACKFILL_USAGE),
    };
    let (owner, repo) = target
        .split_once('/')
        .filter(|(owner, repo)| !owner.is_empty() && !repo.is_empty() && !repo.contains('/'))
        .ok_or_else(|| {
            anyhow::anyhow!("expected <owner>/<repo>, got {target}\n\n{BACKFILL_USAGE}")
        })?;
    let state = app_state_from_env(RuntimeRole::Api).await?;
    let result = api::backfill_native(&state, owner, repo, dry_run).await;
    state.shutdown().await;
    println!("{}", serde_json::to_string(&result?)?);
    Ok(())
}

async fn app_state_from_env(role: RuntimeRole) -> anyhow::Result<AppState> {
    #[cfg(feature = "local-dev")]
    {
        if api::dev::is_local_dev_env() {
            return api::dev::app_state_from_env(role).await;
        }
    }

    #[cfg(not(feature = "local-dev"))]
    {
        if std::env::var("SCOPE_ENV").ok().as_deref() == Some("local") {
            anyhow::bail!("SCOPE_ENV=local requires running the API with --features local-dev");
        }
    }

    AppState::from_env(role).await
}

async fn serve(addr: SocketAddr, state: AppState, role: RuntimeRole) -> anyhow::Result<()> {
    let shutdown_state = state.clone();
    let event_streams = state.clone();
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("binding server on {addr}"))?;
    let background_work = state.start_background_work();
    let stop_background_work = background_work.stop_signal();
    let app = match role {
        RuntimeRole::Worker => worker_router(state),
        RuntimeRole::All | RuntimeRole::Api => router(state),
    };
    tracing::info!(%addr, ?role, "starting api");
    let result = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        shutdown_signal().await;
        stop_background_work.send_replace(true);
        event_streams.end_event_streams();
    })
    .await
    .context("serving api");
    background_work.shutdown().await;
    shutdown_state.shutdown().await;

    result
}
