use anyhow::Context;
use api::{AppState, RuntimeRole, router, worker_router};
use scope_service_runtime::{block_on_listening_runtime, init_telemetry, shutdown_signal};
use std::{
    net::{Ipv6Addr, SocketAddr},
    process::ExitCode,
};

#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

fn main() -> anyhow::Result<ExitCode> {
    if let Some(code) = scope_dependency_analyzer::run_requested_analysis(std::env::args_os()) {
        return Ok(code);
    }
    scope_git_process::install_pid1_reaper_if_needed()?;
    let telemetry = init_telemetry("api", "api=info,scope_postgres=info")?;
    let result = block_on_listening_runtime(run());
    telemetry.shutdown();
    result?.map(|()| ExitCode::SUCCESS)
}

async fn run() -> anyhow::Result<()> {
    let port = scope_service_runtime::port_from_env(8080);
    let addr = SocketAddr::from((Ipv6Addr::UNSPECIFIED, port));
    let role = RuntimeRole::from_env()?;
    let state = app_state_from_env(role).await?;

    drop(state.prepare_recent_repositories().await);
    serve(addr, state, role).await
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
