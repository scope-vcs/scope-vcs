use anyhow::Context as _;
use axum::Router;
use std::{
    net::{Ipv6Addr, SocketAddr},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tokio::sync::Notify;

pub fn port_from_env(default: u16) -> u16 {
    std::env::var("PORT")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

pub async fn serve(port: u16, router: Router, service: &str) -> anyhow::Result<()> {
    let address = SocketAddr::from((Ipv6Addr::UNSPECIFIED, port));
    let listener = tokio::net::TcpListener::bind(address)
        .await
        .with_context(|| format!("binding {service} on {address}"))?;
    tracing::info!(%address, "starting {service}");
    axum::serve(listener, router.layer(crate::request_tracing()))
        .with_graceful_shutdown(shutdown_signal())
        .await
        .with_context(|| format!("serving {service}"))
}

static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);
static SHUTDOWN: Notify = Notify::const_new();

pub fn shutdown_requested() -> bool {
    SHUTDOWN_REQUESTED.load(Ordering::Acquire)
}

pub async fn shutdown_signal() {
    let requested = SHUTDOWN.notified();
    tokio::pin!(requested);
    requested.as_mut().enable();
    if shutdown_requested() {
        return;
    }
    tokio::select! {
        () = os_shutdown_signal() => {
            SHUTDOWN_REQUESTED.store(true, Ordering::Release);
            SHUTDOWN.notify_waiters();
        }
        () = requested => {}
    }
}

async fn os_shutdown_signal() {
    let ctrl_c = async {
        #[expect(clippy::expect_used)]
        tokio::signal::ctrl_c()
            .await
            .expect("a service must be able to install its Ctrl+C handler");
    };
    #[cfg(unix)]
    let terminate = async {
        #[expect(clippy::expect_used)]
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("a service must be able to install its termination handler")
            .recv()
            .await;
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
}

pub async fn wait_or_shutdown(duration: Duration) -> bool {
    tokio::select! {
        () = shutdown_signal() => true,
        () = tokio::time::sleep(duration) => false,
    }
}
