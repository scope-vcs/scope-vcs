use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header::CONTENT_TYPE},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use scope_api_contract::routes;
use scope_domain::{
    policy::ScopePath,
    repo_config::{RepoConfig, RepoConfigFileRule},
    views::{ViewId, ZoneId},
};
use scope_vcs::{
    ApplyRequest, ApplyResponse, ChangeId, CommittedZone, DeltaOp, FileMode, HashDomain,
    NATIVE_PROTOCOL_VERSION, OBJECT_FRAMES_VERSION, OBJECT_FRAMES_VERSION_HEADER, ObjectId,
    ObjectsRequest, OpenRequest, OpenResponse, PrepareRequest, PrepareResponse,
    PublishedSlabDescriptor, SyncRequest, SyncResponse, UPLOAD_CONTENT_TYPE, WireObject, ZoneDelta,
    ZoneFrontierSummary, ZoneManifest, blob_id, decode_upload, encode_object_frames,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

pub(crate) const REPO_ID: &str = "adam/demo";
pub(crate) const DEFAULT_INCARNATION: &str = "inc-1";
pub(crate) const MAX_WANTED_OBJECTS: usize = 4096;
type Reply<T> = Result<Json<T>, (StatusCode, String)>;
type Frames = ([(axum::http::HeaderName, &'static str); 1], Vec<u8>);

pub(crate) fn zone(raw: &str) -> ZoneId {
    ZoneId::parse(raw).unwrap()
}

pub(crate) fn native_config() -> RepoConfig {
    let mut config = RepoConfig::with_default_zone(zone("public"));
    config.files.rules = vec![RepoConfigFileRule {
        path: "/internal/**".to_string(),
        zone: zone("private"),
    }]
    .into();
    config.validate().unwrap();
    config
}

#[derive(Default)]
struct ZoneLog {
    deltas: Vec<ZoneDelta>,
    manifest: ZoneManifest,
}

type SyncHook = Box<dyn FnOnce(&mut SyncResponse) + Send>;

#[derive(Default)]
pub(crate) struct FakeRepo {
    zones: BTreeMap<ZoneId, ZoneLog>,
    objects: BTreeMap<ObjectId, Vec<u8>>,
    object_zones: BTreeMap<ObjectId, BTreeSet<ZoneId>>,
    slab_of: BTreeMap<ObjectId, (ZoneId, String)>,
    tickets: BTreeMap<String, BTreeMap<ZoneId, u64>>,
    latest: Option<ChangeId>,
    pub(crate) disconnect_after_apply: bool,
    pub(crate) truncate_next_objects: bool,
    pub(crate) lost_apply: Option<(ApplyRequest, ApplyResponse)>,
    changes: u8,
    pub(crate) incarnation_id: Option<String>,
    pub(crate) config: Option<RepoConfig>,
    pub(crate) log: Vec<String>,
    pub(crate) before_sync_reply: Option<SyncHook>,
    pub(crate) public_floor: u64,
    pub(crate) sync_objects: Vec<ObjectId>,
    pub(crate) uploads: Vec<ObjectId>,
    pub(crate) wanted: Vec<Vec<ObjectId>>,
    pub(crate) protocol_version: Option<u16>,
    pub(crate) session_calls: usize,
}

pub(crate) type Shared = Arc<Mutex<FakeRepo>>;

impl FakeRepo {
    pub(crate) fn config(&self) -> RepoConfig {
        self.config.clone().unwrap_or_else(native_config)
    }

    pub(crate) fn incarnation(&self) -> String {
        self.incarnation_id
            .clone()
            .unwrap_or_else(|| DEFAULT_INCARNATION.to_string())
    }

    pub(crate) fn commit(&mut self, files: &[(&str, Option<&str>)], slab: bool) -> ChangeId {
        let ops = files
            .iter()
            .map(|(path, content)| {
                let path = ScopePath::parse(path).unwrap();
                match content {
                    Some(content) => {
                        let id = blob_id(content.as_bytes());
                        self.objects.insert(id, content.as_bytes().to_vec());
                        DeltaOp::Upsert {
                            path,
                            mode: FileMode::Regular,
                            object_id: id,
                            size_bytes: content.len() as u64,
                        }
                    }
                    None => DeltaOp::Delete { path },
                }
            })
            .collect::<Vec<_>>();
        if slab {
            let config = self.config();
            for op in &ops {
                if let DeltaOp::Upsert {
                    path, object_id, ..
                } = op
                {
                    let zone = config.label_for_path(path);
                    let slab_id = format!("slab-{zone}-{}", self.changes);
                    self.slab_of.insert(*object_id, (zone, slab_id));
                }
            }
        }
        self.commit_ops(ops, "seed")
    }

    fn commit_ops(&mut self, ops: Vec<DeltaOp>, message: &str) -> ChangeId {
        self.commit_zones(ops, message).0
    }

    fn commit_zones(
        &mut self,
        ops: Vec<DeltaOp>,
        message: &str,
    ) -> (ChangeId, BTreeMap<ZoneId, CommittedZone>) {
        self.changes += 1;
        let change_id = ChangeId::from_bytes([self.changes; 16]);
        let config = self.config();
        let mut grouped = BTreeMap::<ZoneId, Vec<DeltaOp>>::new();
        let mut committed = BTreeMap::new();
        for op in ops {
            grouped
                .entry(config.label_for_path(op.path()))
                .or_default()
                .push(op);
        }
        for (zone, ops) in grouped {
            for op in &ops {
                if let DeltaOp::Upsert { object_id, .. } = op {
                    self.object_zones
                        .entry(*object_id)
                        .or_default()
                        .insert(zone.clone());
                }
            }
            let log = self.zones.entry(zone.clone()).or_default();
            let parent_seq = log.deltas.len() as u64;
            committed.insert(
                zone,
                CommittedZone {
                    parent_seq,
                    zone_seq: parent_seq + 1,
                },
            );
            let delta = ZoneDelta {
                zone_seq: parent_seq + 1,
                change_id,
                parent_seq,
                author_id: "usr_test".into(),
                message: message.into(),
                occurred_at_unix: 0,
                ops: ZoneDelta::sorted_ops(ops),
            };
            log.manifest = std::mem::take(&mut log.manifest)
                .apply_delta(&delta)
                .unwrap();
            log.deltas.push(delta);
        }
        self.latest = Some(change_id);
        (change_id, committed)
    }

    fn moved_since(&self, zone: &ZoneId, expected: u64, ops: &[DeltaOp]) -> bool {
        let Some(log) = self.zones.get(zone) else {
            return false;
        };
        let touched = |path: &ScopePath| {
            ops.iter().any(|op| {
                let (left, right) = (path.as_str(), op.path().as_str());
                left == right
                    || left.starts_with(&format!("{right}/"))
                    || right.starts_with(&format!("{left}/"))
            })
        };
        log.deltas[expected as usize..]
            .iter()
            .flat_map(|delta| &delta.ops)
            .any(|op| touched(op.path()))
    }

    fn head(&self, zone: &ZoneId) -> u64 {
        self.zones
            .get(zone)
            .map_or(0, |log| log.deltas.len() as u64)
    }

    pub(crate) fn content(&self, path: &str) -> Option<String> {
        let path = ScopePath::parse(path).unwrap();
        let config = self.config();
        let entry = self
            .zones
            .get(&config.label_for_path(&path))?
            .manifest
            .get(&path)?;
        Some(String::from_utf8(self.objects[&entry.object_id].clone()).unwrap())
    }

    fn descriptor(zone: &ZoneId, slab_id: &str) -> PublishedSlabDescriptor {
        PublishedSlabDescriptor {
            zone: zone.clone(),
            slab_id: slab_id.to_string(),
            min_seq: 1,
            max_seq: 1,
            compressed_bytes: 1,
        }
    }
}

type ViewScope = (RepoConfig, ViewId, Vec<ZoneId>);

fn view_of(repo: &FakeRepo, raw: &str) -> Result<ViewScope, (StatusCode, String)> {
    let config = repo.config();
    let view = ViewId::parse(raw).map_err(|_| (StatusCode::NOT_FOUND, "view".to_string()))?;
    let zones = config.views().view_zones(&view).into_iter().collect();
    Ok((config, view, zones))
}

async fn open(
    State(shared): State<Shared>,
    Path((view, _, _)): Path<(String, String, String)>,
    Json(request): Json<OpenRequest>,
) -> Reply<OpenResponse> {
    let mut repo = shared.lock().unwrap();
    let (config, view, zones) = view_of(&repo, &view)?;
    repo.log.push(format!("open {view}"));
    let views = config.views().clone();
    let mut summaries = Vec::new();
    let mut inline_manifests = BTreeMap::new();
    for zone in &zones {
        let head = repo.head(zone);
        let shown = repo
            .zones
            .get(zone)
            .map(|log| log.manifest.entries().to_vec())
            .unwrap_or_default()
            .into_iter()
            .filter(|entry| views.shows(&view, &entry.path, zone))
            .collect();
        let bytes = ZoneManifest::from_entries(shown)
            .unwrap()
            .encode_canonical();
        let manifest_id = (head > 0).then(|| ObjectId::hash(HashDomain::Manifest, &bytes));
        if head > 0 {
            inline_manifests.insert(zone.clone(), bytes);
        }
        summaries.push(ZoneFrontierSummary {
            zone: zone.clone(),
            head_seq: head,
            manifest_id,
        });
    }
    let published_slabs = if request.include_history {
        repo.slab_of
            .values()
            .filter(|(zone, _)| zones.contains(zone))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|(zone, slab)| FakeRepo::descriptor(zone, slab))
            .collect()
    } else {
        Vec::new()
    };
    Ok(Json(OpenResponse {
        policy_digest: Some(scope_vcs::policy_digest(&config)),
        protocol_version: repo.protocol_version.unwrap_or(NATIVE_PROTOCOL_VERSION),
        repo_id: REPO_ID.into(),
        incarnation_id: Some(repo.incarnation()),
        view,
        change_id: repo.latest,
        zones: summaries,
        inline_manifests,
        published_slabs,
        manifest_chunks: Vec::new(),
        next_manifest_cursor: None,
    }))
}

async fn sync(
    State(shared): State<Shared>,
    Path((view, _, _)): Path<(String, String, String)>,
    Json(request): Json<SyncRequest>,
) -> Reply<SyncResponse> {
    let mut repo = shared.lock().unwrap();
    let (config, view, zones) = view_of(&repo, &view)?;
    repo.log.push(format!("sync {view}"));
    let views = config.views().clone();
    let refresh_required = repo.public_floor > 0
        && request.checkout.as_ref().is_some_and(|checkout| {
            checkout
                .frontier
                .get(&zone("public"))
                .is_some_and(|seq| *seq <= repo.public_floor)
        });
    let (mut deltas, mut frontier, mut objects) = (BTreeMap::new(), BTreeMap::new(), Vec::new());
    let mut slabs = BTreeSet::new();
    for zone in &zones {
        let head = repo.head(zone);
        let known = request.frontier.get(zone).copied().unwrap_or(0);
        if refresh_required || known >= head {
            frontier.insert(zone.clone(), head);
            continue;
        }
        frontier.insert(zone.clone(), head);
        let zone_deltas = repo.zones[zone].deltas[known as usize..]
            .iter()
            .cloned()
            .map(|mut delta| {
                delta.ops.retain(|op| views.shows(&view, op.path(), zone));
                delta
            })
            .collect::<Vec<_>>();
        let ids = zone_deltas
            .iter()
            .flat_map(|delta| &delta.ops)
            .filter_map(|op| match op {
                DeltaOp::Upsert { object_id, .. } => Some(*object_id),
                DeltaOp::Delete { .. } => None,
            })
            .collect::<BTreeSet<_>>();
        for id in ids.into_iter().filter(|_| request.include_objects) {
            match repo.slab_of.get(&id) {
                Some(slab) => {
                    slabs.insert(slab.clone());
                }
                None => objects.push(WireObject {
                    zone: zone.clone(),
                    id,
                    bytes: repo.objects[&id].clone(),
                }),
            }
        }
        deltas.insert(zone.clone(), zone_deltas);
    }
    repo.sync_objects
        .extend(objects.iter().map(|object: &WireObject| object.id));
    let mut response = SyncResponse {
        policy_digest: Some(scope_vcs::policy_digest(&config)),
        snapshot_id: Some(format!("{}-{view}", repo.changes)),
        refresh_required,
        incarnation_id: Some(repo.incarnation()),
        change_id: repo.latest,
        frontier,
        deltas,
        objects,
        published_slabs: slabs
            .iter()
            .map(|(zone, slab)| FakeRepo::descriptor(zone, slab))
            .collect(),
        has_more: false,
    };
    let before_reply = repo.before_sync_reply.take();
    drop(repo);
    if let Some(before_reply) = before_reply {
        tokio::task::block_in_place(|| before_reply(&mut response));
    }
    Ok(Json(response))
}

fn frames(repo: &FakeRepo, headers: &HeaderMap, ids: impl IntoIterator<Item = ObjectId>) -> Frames {
    let version = headers
        .get(OBJECT_FRAMES_VERSION_HEADER)
        .and_then(|value| value.to_str().ok()?.parse().ok())
        .unwrap_or(OBJECT_FRAMES_VERSION);
    let objects = ids
        .into_iter()
        .map(|id| (id, repo.objects[&id].as_slice()))
        .collect::<Vec<_>>();
    (
        [(CONTENT_TYPE, UPLOAD_CONTENT_TYPE)],
        encode_object_frames(version, &objects).unwrap(),
    )
}

async fn slab(
    State(shared): State<Shared>,
    Path((view, _, _, zone_raw, slab_id)): Path<(String, String, String, String, String)>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let mut repo = shared.lock().unwrap();
    let (_, view, zones) = view_of(&repo, &view)?;
    let zone = zone(&zone_raw);
    if !zones.contains(&zone) {
        return Err((StatusCode::NOT_FOUND, "slab".to_string()));
    }
    repo.log.push(format!("slab {view} {slab_id}"));
    let ids = repo
        .slab_of
        .iter()
        .filter(|(_, (slab_zone, id))| slab_zone == &zone && id == &slab_id)
        .map(|(id, _)| *id)
        .collect::<Vec<_>>();
    Ok(frames(&repo, &headers, ids))
}

async fn objects(
    State(shared): State<Shared>,
    Path((view, _, _)): Path<(String, String, String)>,
    headers: HeaderMap,
    Json(request): Json<ObjectsRequest>,
) -> impl IntoResponse {
    let mut repo = shared.lock().unwrap();
    let (_, view, zones) = view_of(&repo, &view)?;
    let wanted = request.object_ids.into_iter().collect::<BTreeSet<_>>();
    if wanted.len() > MAX_WANTED_OBJECTS {
        return Err((StatusCode::BAD_REQUEST, "too many objects".into()));
    }
    repo.log.push(format!("objects {view} {}", wanted.len()));
    repo.wanted.push(wanted.iter().copied().collect());
    let readable = wanted
        .into_iter()
        .filter(|id| {
            repo.object_zones
                .get(id)
                .is_some_and(|owners| owners.iter().any(|zone| zones.contains(zone)))
        })
        .collect::<Vec<_>>();
    let mut reply = frames(&repo, &headers, readable);
    if std::mem::take(&mut repo.truncate_next_objects) {
        reply.1.truncate(reply.1.len() - 1);
    }
    Ok::<_, (StatusCode, String)>(reply)
}

async fn prepare(
    State(shared): State<Shared>,
    Path((view, _, _)): Path<(String, String, String)>,
    Json(request): Json<PrepareRequest>,
) -> Reply<PrepareResponse> {
    let mut repo = shared.lock().unwrap();
    let (config, view, _) = view_of(&repo, &view)?;
    repo.log.push(format!("prepare {view}"));
    let current_incarnation = repo.incarnation();
    if let Some(expected) = request.expected_incarnation_id.as_deref()
        && expected != current_incarnation
    {
        return Err((
            StatusCode::CONFLICT,
            "repository was recreated; clone again with scope clone --native".into(),
        ));
    }
    let mut expected = BTreeMap::new();
    let mut missing = BTreeSet::new();
    for op in &request.ops {
        if !config.view_shows_path(&view, op.path()) {
            return Err((
                StatusCode::BAD_REQUEST,
                format!("outside view {}", op.path()),
            ));
        }
        let zone = config.label_for_path(op.path());
        let head = repo.head(&zone);
        let claimed = request.expected_zone_seqs.get(&zone).copied();
        if claimed.is_some_and(|claimed| claimed > head) {
            return Err((StatusCode::CONFLICT, format!("zone {zone} moved")));
        }
        expected.insert(zone, claimed.unwrap_or(head));
        if let DeltaOp::Upsert { object_id, .. } = op
            && !repo.objects.contains_key(object_id)
        {
            missing.insert(*object_id);
        }
    }
    let ticket_id = format!("ticket-{}-{}", repo.changes, repo.tickets.len());
    repo.tickets.insert(ticket_id.clone(), expected);
    Ok(Json(PrepareResponse {
        ticket_id,
        missing_object_ids: missing.into_iter().collect(),
        expires_at_unix: i64::MAX,
    }))
}

async fn apply(
    State(shared): State<Shared>,
    Path((view, _, _)): Path<(String, String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, (StatusCode, String)> {
    if headers
        .get(CONTENT_TYPE)
        .is_none_or(|value| value != UPLOAD_CONTENT_TYPE)
    {
        return Err((StatusCode::BAD_REQUEST, "expected a binary upload".into()));
    }
    let request: ApplyRequest = decode_upload(&body, usize::MAX, u64::MAX)
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?;
    let mut repo = shared.lock().unwrap();
    let (config, view, zones) = view_of(&repo, &view)?;
    repo.log.push(format!("apply {view}"));
    if let Some((original, receipt)) = &repo.lost_apply
        && original.ticket_id == request.ticket_id
    {
        if *original != request {
            return Err((StatusCode::CONFLICT, "changed attempt".into()));
        }
        return Ok(Json(receipt).into_response());
    }
    let expected = repo
        .tickets
        .remove(&request.ticket_id)
        .ok_or((StatusCode::NOT_FOUND, "ticket".to_string()))?;
    for (zone, head) in &expected {
        if repo.head(zone) != *head && repo.moved_since(zone, *head, &request.ops) {
            return Err((StatusCode::CONFLICT, format!("zone {zone} moved")));
        }
    }
    for upload in &request.uploaded_objects {
        if blob_id(&upload.bytes) != upload.object_id {
            return Err((StatusCode::BAD_REQUEST, "hash mismatch".into()));
        }
        repo.uploads.push(upload.object_id);
        repo.objects.insert(upload.object_id, upload.bytes.clone());
    }
    for op in &request.ops {
        if let DeltaOp::Upsert { object_id, .. } = op
            && !repo.objects.contains_key(object_id)
        {
            return Err((StatusCode::BAD_REQUEST, format!("missing {object_id}")));
        }
    }
    let (change_id, committed_zones) = repo.commit_zones(request.ops.clone(), &request.message);
    let frontier = zones
        .iter()
        .map(|zone| (zone.clone(), repo.head(zone)))
        .collect();
    let response = ApplyResponse {
        change_id,
        frontier,
        committed_zones,
        policy_digest: scope_vcs::policy_digest(&config),
        merged_paths: 0,
    };
    if std::mem::take(&mut repo.disconnect_after_apply) {
        repo.lost_apply = Some((request, response));
        let reset = futures_util::stream::once(async {
            Err::<Bytes, _>(std::io::Error::from(std::io::ErrorKind::ConnectionReset))
        });
        return Ok(Response::new(Body::from_stream(reset)));
    }
    Ok(Json(response).into_response())
}

pub(crate) fn router(shared: Shared) -> Router {
    Router::new()
        .route(routes::VCS_OPEN, post(open))
        .route(routes::VCS_SYNC, post(sync))
        .route(routes::VCS_SLAB, get(slab))
        .route(routes::VCS_OBJECTS, post(objects))
        .route(routes::VCS_PREPARE, post(prepare))
        .route(routes::VCS_APPLY, post(apply))
        .with_state(shared)
}
