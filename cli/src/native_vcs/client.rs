use crate::api::{ApiSession, decode_json_response, http_client_builder, successful_response};
use anyhow::Context;
use reqwest::{
    Method, StatusCode,
    blocking::{Client, RequestBuilder, Response},
    header::CONTENT_TYPE,
};
use scope_api_contract::routes;
use scope_domain::views::{ViewId, ZoneId};
use scope_vcs::{
    ApplyRequest, ApplyResponse, DEFAULT_OPEN_PAGE_ENTRIES, NATIVE_PROTOCOL_VERSION,
    NativeRequestRevisionRequest, NativeRequestRevisionResponse, OBJECT_FRAMES_VERSION_HEADER,
    OBJECT_FRAMES_VERSION_V2, ObjectId, ObjectsRequest, OpenPage, OpenPages, OpenRequest,
    OpenResponse, PrepareRequest, PrepareResponse, SyncRequest, SyncResponse, UPLOAD_CONTENT_TYPE,
    UploadRequest, decode_object_frames, encode_upload,
};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    collections::HashSet,
    io::Read as _,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

const NATIVE_TIMEOUT: Duration = Duration::from_secs(300);
const OPEN_ATTEMPTS: usize = 3;
const MANIFEST_CHANGED: &str = "changed while it was being read";
const MAX_FRAMES_RAW_BYTES: u64 = 1 << 30;

pub(crate) fn native_http_client() -> anyhow::Result<Client> {
    http_client_builder()
        .timeout(NATIVE_TIMEOUT)
        .build()
        .context("build native VCS HTTP client")
}

pub(crate) struct NativeRemote<'a> {
    api: ApiSession<'a>,
    owner: String,
    repo: String,
    round_trips: AtomicUsize,
}

impl<'a> NativeRemote<'a> {
    pub(crate) fn new(api: ApiSession<'a>, owner: &str, repo: &str) -> Self {
        Self {
            api,
            owner: owner.to_string(),
            repo: repo.to_string(),
            round_trips: AtomicUsize::new(0),
        }
    }

    pub(crate) fn round_trips(&self) -> usize {
        self.round_trips.load(Ordering::Relaxed)
    }

    fn request<B: Serialize>(
        &self,
        method: Method,
        path: String,
        body: Option<&B>,
    ) -> anyhow::Result<RequestBuilder> {
        self.round_trips.fetch_add(1, Ordering::Relaxed);
        let request = self
            .api
            .client
            .request(method, format!("{}{}", self.api.base_url, path))
            .bearer_auth(self.api.bearer.current()?);
        Ok(match body {
            Some(body) => request.json(body),
            None => request,
        })
    }

    fn send<B: Serialize>(
        &self,
        method: Method,
        path: String,
        body: Option<&B>,
        context: &str,
    ) -> anyhow::Result<Response> {
        self.request(method, path, body)?
            .send()
            .with_context(|| context.to_string())
    }

    fn call<B: Serialize, R: DeserializeOwned>(
        &self,
        method: Method,
        path: String,
        body: Option<&B>,
        context: &str,
    ) -> anyhow::Result<R> {
        decode_json_response(self.send(method, path, body, context)?, context)
    }

    fn call_frames<B: Serialize>(
        &self,
        method: Method,
        path: String,
        body: Option<&B>,
        context: &str,
    ) -> anyhow::Result<Vec<(ObjectId, Vec<u8>)>> {
        let response = self
            .request(method, path, body)?
            .header(
                OBJECT_FRAMES_VERSION_HEADER,
                OBJECT_FRAMES_VERSION_V2.to_string(),
            )
            .send()
            .with_context(|| context.to_string())?;
        let mut response = successful_response(response, context)?;
        let mut bytes = Vec::new();
        response
            .by_ref()
            .take(MAX_FRAMES_RAW_BYTES + 1)
            .read_to_end(&mut bytes)
            .with_context(|| format!("read {context} response"))?;
        if bytes.len() as u64 > MAX_FRAMES_RAW_BYTES {
            anyhow::bail!("{context} response exceeds {MAX_FRAMES_RAW_BYTES} bytes");
        }
        decode_object_frames(&bytes, MAX_FRAMES_RAW_BYTES)
            .with_context(|| format!("decode {context} response"))
    }

    pub(crate) fn open(
        &self,
        view: &ViewId,
        request: &OpenRequest,
    ) -> anyhow::Result<OpenResponse> {
        let max_manifest_entries = request
            .max_manifest_entries
            .or(Some(DEFAULT_OPEN_PAGE_ENTRIES));
        for _ in 0..OPEN_ATTEMPTS {
            let mut pages = OpenPages::default();
            let mut cursor = None;
            let mut seen = HashSet::new();
            loop {
                let page = match self.open_page(
                    view,
                    &OpenRequest {
                        manifest_cursor: cursor.clone(),
                        max_manifest_entries,
                        ..request.clone()
                    },
                )? {
                    Some(page) => page,
                    None => break,
                };
                if page.next_manifest_cursor.is_some() && page.manifest_chunks.is_empty() {
                    anyhow::bail!("Scope sent an empty native manifest page");
                }
                match pages
                    .push(page)
                    .context("assemble native zone manifest pages")?
                {
                    OpenPage::More(next) if seen.insert(next.clone()) => cursor = Some(next),
                    OpenPage::More(_) => anyhow::bail!("Scope repeated a native manifest page"),
                    OpenPage::Complete => {
                        return pages.finish().context("verify native zone manifests");
                    }
                    OpenPage::Moved => break,
                }
            }
        }
        anyhow::bail!("the repository kept changing while Scope opened it; retry")
    }

    fn open_page(
        &self,
        view: &ViewId,
        request: &OpenRequest,
    ) -> anyhow::Result<Option<OpenResponse>> {
        let context = "open native workspace";
        let response = self.send(
            Method::POST,
            routes::vcs_open(view.as_str(), &self.owner, &self.repo),
            Some(request),
            context,
        )?;
        if response.status() == StatusCode::CONFLICT {
            let error = successful_response(response, context)
                .err()
                .unwrap_or_else(|| anyhow::anyhow!("{context}: conflict"));
            if request.manifest_cursor.is_some() || format!("{error:#}").contains(MANIFEST_CHANGED)
            {
                return Ok(None);
            }
            return Err(error);
        }
        let response: serde_json::Value = decode_json_response(response, context)?;
        let version = response
            .get("protocol_version")
            .and_then(|value| value.as_u64());
        if version != Some(u64::from(NATIVE_PROTOCOL_VERSION)) {
            anyhow::bail!(
                "Scope speaks native VCS protocol version {} but this CLI speaks version {NATIVE_PROTOCOL_VERSION}; upgrade the Scope CLI and retry",
                version.map_or_else(|| "unknown".to_string(), |version| version.to_string()),
            );
        }
        serde_json::from_value(response)
            .context("parse open native workspace response")
            .map(Some)
    }

    pub(crate) fn sync(
        &self,
        view: &ViewId,
        request: &SyncRequest,
    ) -> anyhow::Result<SyncResponse> {
        self.call(
            Method::POST,
            routes::vcs_sync(view.as_str(), &self.owner, &self.repo),
            Some(request),
            "sync native workspace",
        )
    }

    pub(crate) fn prepare(
        &self,
        view: &ViewId,
        request: &PrepareRequest,
    ) -> anyhow::Result<PrepareResponse> {
        self.call(
            Method::POST,
            routes::vcs_prepare(view.as_str(), &self.owner, &self.repo),
            Some(request),
            "prepare native push",
        )
    }

    fn upload<T: UploadRequest, R: DeserializeOwned>(
        &self,
        path: String,
        request: T,
        context: &str,
    ) -> anyhow::Result<R> {
        let body = encode_upload(request).with_context(|| format!("encode {context}"))?;
        let response = self
            .request::<()>(Method::POST, path, None)?
            .header(CONTENT_TYPE, UPLOAD_CONTENT_TYPE)
            .body(body)
            .send()
            .with_context(|| context.to_string())?;
        decode_json_response(response, context)
    }

    pub(crate) fn apply(
        &self,
        view: &ViewId,
        request: ApplyRequest,
    ) -> anyhow::Result<ApplyResponse> {
        self.upload(
            routes::vcs_apply(view.as_str(), &self.owner, &self.repo),
            request,
            "apply native push",
        )
    }

    pub(crate) fn request_revision(
        &self,
        view: &ViewId,
        request_id: &str,
        request: NativeRequestRevisionRequest,
    ) -> anyhow::Result<NativeRequestRevisionResponse> {
        self.upload(
            routes::vcs_request_revisions(view.as_str(), &self.owner, &self.repo, request_id),
            request,
            "push native request revision",
        )
    }

    pub(crate) fn slab(
        &self,
        view: &ViewId,
        zone: &ZoneId,
        slab_id: &str,
    ) -> anyhow::Result<Vec<(ObjectId, Vec<u8>)>> {
        self.call_frames::<()>(
            Method::GET,
            routes::vcs_slab(
                view.as_str(),
                &self.owner,
                &self.repo,
                zone.as_str(),
                slab_id,
            ),
            None,
            "download native object slab",
        )
    }

    pub(crate) fn objects(
        &self,
        view: &ViewId,
        object_ids: &[ObjectId],
    ) -> anyhow::Result<Vec<(ObjectId, Vec<u8>)>> {
        self.call_frames(
            Method::POST,
            routes::vcs_objects(view.as_str(), &self.owner, &self.repo),
            Some(&ObjectsRequest {
                object_ids: object_ids.to_vec(),
            }),
            "download native objects",
        )
    }
}
