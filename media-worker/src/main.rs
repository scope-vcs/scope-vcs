mod cleanup;
mod codec;
mod config;
mod health;
mod jobs;
mod lease;
mod process;
mod runtime;
mod scratch;

use anyhow::Context as _;
use codec::{CodecOutput, CodecPipeline, PlaybackConversion};
use config::{CodecLimits, CodecPrograms, WorkerSettings};
use health::WorkerHealth;
use scope_domain::requests::attachments::{
    RequestAttachmentDerivativeKind as DerivativeKind, RequestAttachmentKind as MediaKind,
    RequestAttachmentProcessingLane as ProcessingLane,
};
use scope_postgres::db::MetadataStore;
use scratch::ScratchSpace;
use std::{path::Path, time::Duration};
use tokio::task::JoinSet;

fn main() -> anyhow::Result<()> {
    let telemetry = scope_service_runtime::init_telemetry(
        "media-worker",
        "scope_media_worker=info,scope_postgres=info",
    )?;
    let result = run_command();
    telemetry.shutdown();
    result
}

#[tokio::main]
async fn run_command() -> anyhow::Result<()> {
    let mut args = std::env::args_os();
    let _program = args.next();
    match args.next().as_deref().and_then(|value| value.to_str()) {
        None => run_service().await,
        Some("codec-info") if args.next().is_none() => codec_info().await,
        Some("codec-self-test") => {
            let fixture_dir = args
                .next()
                .context("usage: scope-media-worker codec-self-test FIXTURE_DIR")?;
            if args.next().is_some() {
                anyhow::bail!("usage: scope-media-worker codec-self-test FIXTURE_DIR");
            }
            codec_self_test(Path::new(&fixture_dir)).await
        }
        Some(command) => anyhow::bail!("unknown scope-media-worker command: {command}"),
    }
}

async fn run_service() -> anyhow::Result<()> {
    let settings = WorkerSettings::from_env()?;
    let scratch = ScratchSpace::prepare(settings.scratch_root.clone())?;
    let pipeline = CodecPipeline::new(
        settings.codec_programs.clone(),
        settings.codec_limits.clone(),
    );
    let capabilities = pipeline
        .verify_capabilities(&settings.scratch_root)
        .await
        .context("checking required media codecs")?;
    tracing::info!(capabilities = %serde_json::to_string(&capabilities)?, "media codecs ready");

    let storage = scope_media_storage::MediaStorageSettings::from_env()?
        .connect(settings.concurrency.storage_operations)
        .context("configuring encrypted media storage")?;
    let health = WorkerHealth::new(settings.poll_interval);
    health.mark_codecs_ready();
    let mut health_task = tokio::spawn(health.clone().serve(settings.health_port));
    let Some(metadata) = connect_metadata(&settings, &health, &mut health_task).await? else {
        return Ok(());
    };

    let mut worker_loops = JoinSet::new();
    for (lane, workers) in [
        (ProcessingLane::Photo, settings.concurrency.photo_lanes),
        (ProcessingLane::General, settings.concurrency.general_lanes),
    ] {
        for _ in 0..workers {
            worker_loops.spawn(jobs::run_processing_loop(
                lane,
                metadata.clone(),
                storage.clone(),
                pipeline.clone(),
                scratch.clone(),
                settings.clone(),
                health.clone(),
            ));
        }
    }
    worker_loops.spawn(cleanup::run(metadata, storage, settings, health));

    supervise(health_task, worker_loops).await
}

async fn supervise(
    mut health_task: tokio::task::JoinHandle<anyhow::Result<()>>,
    mut worker_loops: JoinSet<anyhow::Result<()>>,
) -> anyhow::Result<()> {
    let mut health_running = true;
    let result = loop {
        let result = tokio::select! {
            result = &mut health_task, if health_running => {
                health_running = false;
                flatten_task("health server", result)
            }
            Some(result) = worker_loops.join_next() => flatten_task("media worker loop", result),
            else => break Ok(()),
        };
        if result.is_err() {
            break result;
        }
    };
    health_task.abort();
    worker_loops.shutdown().await;
    result
}

async fn connect_metadata(
    settings: &WorkerSettings,
    health: &WorkerHealth,
    health_task: &mut tokio::task::JoinHandle<anyhow::Result<()>>,
) -> anyhow::Result<Option<MetadataStore>> {
    loop {
        let connection = MetadataStore::connect_with_config(settings.metadata_pool.clone());
        tokio::pin!(connection);
        let attempt = tokio::select! {
            result = &mut connection => result,
            result = &mut *health_task => return flatten_task("health server", result).map(|()| None),
        };
        match attempt {
            Ok(metadata) => return Ok(Some(metadata)),
            Err(error) => {
                health.mark_dependencies_waiting();
                tracing::warn!(%error, "media worker database or schema is unavailable");
            }
        }
        tokio::select! {
            result = &mut *health_task => return flatten_task("health server", result).map(|()| None),
            _ = tokio::time::sleep(settings.poll_interval.max(Duration::from_secs(1))) => {},
        }
    }
}

fn flatten_task(
    name: &str,
    result: Result<anyhow::Result<()>, tokio::task::JoinError>,
) -> anyhow::Result<()> {
    result
        .with_context(|| format!("{name} task failed"))?
        .with_context(|| format!("{name} failed"))
}

async fn codec_info() -> anyhow::Result<()> {
    let work = tempfile::tempdir()?;
    let pipeline = CodecPipeline::new(CodecPrograms::from_env(), CodecLimits::default());
    let capabilities = pipeline.verify_capabilities(work.path()).await?;
    println!("{}", serde_json::to_string_pretty(&capabilities)?);
    Ok(())
}

async fn codec_self_test(fixture_dir: &Path) -> anyhow::Result<()> {
    let remux = Some(PlaybackConversion::Remux);
    let transcode = Some(PlaybackConversion::Transcode);
    let cases = [
        ("fixture.png", MediaKind::Photo, false, None),
        ("fixture.jpg", MediaKind::Photo, false, None),
        ("fixture.webp", MediaKind::Photo, false, None),
        ("fixture.gif", MediaKind::Photo, false, None),
        ("fixture.heic", MediaKind::Photo, false, None),
        ("fixture-oriented.jpg", MediaKind::Photo, true, None),
        ("fixture.mp4", MediaKind::Video, false, remux),
        ("fixture-1080p.mp4", MediaKind::Video, false, transcode),
        (
            "fixture-unmapped-audio.mp4",
            MediaKind::Video,
            false,
            transcode,
        ),
        ("fixture.mov", MediaKind::Video, false, remux),
        ("fixture.webm", MediaKind::Video, false, transcode),
        ("fixture-rotated.mov", MediaKind::Video, true, transcode),
        ("fixture-hdr.mp4", MediaKind::Video, false, transcode),
    ];
    let output_root = fixture_dir.join("processed");
    if output_root.exists() {
        std::fs::remove_dir_all(&output_root)?;
    }
    std::fs::create_dir_all(&output_root)?;
    let pipeline = CodecPipeline::new(CodecPrograms::from_env(), CodecLimits::default());
    let capabilities = pipeline.verify_capabilities(&output_root).await?;

    for &(name, kind, rotated, playback) in &cases {
        let source = fixture_dir.join(name);
        let work = output_root.join(name);
        std::fs::create_dir(&work)?;
        let output = pipeline
            .process(&source, &work, kind)
            .await
            .map_err(anyhow::Error::new)
            .with_context(|| format!("processing synthetic fixture {name}"))?;
        assert_fixture(name, &output, kind, rotated)?;
        if output.playback != playback {
            anyhow::bail!("{name} used {:?} instead of {playback:?}", output.playback);
        }
    }
    for name in ["corrupt.jpg", "spoof.jpg"] {
        let source = fixture_dir.join(name);
        let work = output_root.join(name);
        std::fs::create_dir(&work)?;
        if pipeline
            .process(&source, &work, MediaKind::Photo)
            .await
            .is_ok()
        {
            anyhow::bail!("invalid synthetic fixture {name} was accepted");
        }
    }
    let rejections = [
        (
            "fixture-oversize.png",
            MediaKind::Photo,
            codec::CodecFailureKind::MediaLimitExceeded,
        ),
        (
            "fixture.mp4",
            MediaKind::Photo,
            codec::CodecFailureKind::DeclaredKindMismatch,
        ),
    ];
    for (name, declared_kind, expected) in rejections {
        let work = output_root.join(format!("rejected-{name}"));
        std::fs::create_dir(&work)?;
        match pipeline
            .process(&fixture_dir.join(name), &work, declared_kind)
            .await
        {
            Err(error) if error.kind == expected => {}
            Ok(_) => anyhow::bail!("{name} declared as {declared_kind:?} was accepted"),
            Err(error) => anyhow::bail!("{name} failed incorrectly: {error}"),
        }
    }
    println!(
        "{}",
        serde_json::json!({
            "capabilities": capabilities,
            "fixtures": cases.len(),
            "invalid_fixtures": 4,
            "output": output_root,
        })
    );
    Ok(())
}

fn assert_fixture(
    name: &str,
    output: &CodecOutput,
    expected_kind: MediaKind,
    rotated: bool,
) -> anyhow::Result<()> {
    if output.source.kind != expected_kind {
        anyhow::bail!("{name} was classified as the wrong media kind");
    }
    match expected_kind {
        MediaKind::Photo => {
            let preview = output.derivatives.as_slice();
            if preview.len() != 1 || preview[0].kind != DerivativeKind::ImagePreview {
                anyhow::bail!("{name} did not produce exactly one image preview");
            }
            let expected_type = if name.ends_with(".gif") {
                "image/gif"
            } else {
                "image/webp"
            };
            if preview[0].media_type != expected_type {
                anyhow::bail!("{name} preview has the wrong media type");
            }
            if rotated && output.source.width >= output.source.height {
                anyhow::bail!("{name} did not honor its EXIF orientation");
            }
        }
        MediaKind::Video => {
            if output.derivatives.len() != 2
                || output.derivatives[0].kind != DerivativeKind::VideoPlayback
                || output.derivatives[1].kind != DerivativeKind::VideoPoster
            {
                anyhow::bail!("{name} did not produce playback and poster derivatives");
            }
            if rotated && output.source.width >= output.source.height {
                anyhow::bail!("{name} did not honor its display rotation");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    fn spawn_busy_loop(loops: &mut JoinSet<anyhow::Result<()>>) -> Arc<AtomicBool> {
        let finished = Arc::new(AtomicBool::new(false));
        let flag = finished.clone();
        loops.spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            flag.store(true, Ordering::Release);
            Ok(())
        });
        finished
    }

    #[tokio::test(start_paused = true)]
    async fn a_clean_exit_drains_busy_loops_instead_of_aborting_them() {
        let health = tokio::spawn(async { Ok(()) });
        let mut loops = JoinSet::new();
        loops.spawn(async { Ok(()) });
        let busy_finished = spawn_busy_loop(&mut loops);
        supervise(health, loops).await.unwrap();
        assert!(busy_finished.load(Ordering::Acquire));
    }

    #[tokio::test(start_paused = true)]
    async fn a_failure_aborts_remaining_loops_and_is_reported() {
        let health = tokio::spawn(std::future::pending());
        let mut loops = JoinSet::new();
        loops.spawn(async { anyhow::bail!("lost storage") });
        let busy_finished = spawn_busy_loop(&mut loops);
        let error = supervise(health, loops).await.unwrap_err();
        assert!(format!("{error:#}").contains("lost storage"), "{error:#}");
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(!busy_finished.load(Ordering::Acquire));
    }

    #[tokio::test(start_paused = true)]
    async fn a_panic_while_draining_is_reported() {
        let health = tokio::spawn(async { Ok(()) });
        let mut loops = JoinSet::new();
        loops.spawn(async { Ok(()) });
        loops.spawn(async {
            tokio::time::sleep(Duration::from_secs(30)).await;
            panic!("loop panicked")
        });
        let error = supervise(health, loops).await.unwrap_err();
        assert!(
            format!("{error:#}").contains("media worker loop task failed"),
            "{error:#}"
        );
    }
}
