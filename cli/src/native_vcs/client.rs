use crate::api::{ApiSession, decode_json_response, http_client_builder, successful_response};
use anyhow::Context;
use reqwest::{
    Method,
    blocking::{Client, Response},
};
use scope_api_contract::routes;
use scope_domain::views::{ViewId, ZoneId};
use scope_vcs::{
    ApplyRequest, ApplyResponse, NATIVE_PROTOCOL_VERSION, ObjectId, ObjectsRequest, OpenRequest,
    OpenResponse, PrepareRequest, PrepareResponse, SyncRequest, SyncResponse, decode_object_frames,
};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

const NATIVE_TIMEOUT: Duration = Duration::from_secs(300);

pub fn native_http_client() -> anyhow::Result<Client> {
    http_client_builder()
        .timeout(NATIVE_TIMEOUT)
        .build()
        .context("build native VCS HTTP client")
}

pub struct NativeRemote<'a> {
    api: ApiSession<'a>,
    owner: String,
    repo: String,
    round_trips: AtomicUsize,
}

impl<'a> NativeRemote<'a> {
    pub fn new(api: ApiSession<'a>, owner: &str, repo: &str) -> Self {
        Self {
            api,
            owner: owner.to_string(),
            repo: repo.to_string(),
            round_trips: AtomicUsize::new(0),
        }
    }

    pub fn round_trips(&self) -> usize {
        self.round_trips.load(Ordering::Relaxed)
    }

    fn send<B: Serialize>(
        &self,
        method: Method,
        path: String,
        body: Option<&B>,
        context: &str,
    ) -> anyhow::Result<Response> {
        self.round_trips.fetch_add(1, Ordering::Relaxed);
        let mut request = self
            .api
            .client
            .request(method, format!("{}{}", self.api.base_url, path))
            .bearer_auth(self.api.bearer.current()?);
        if let Some(body) = body {
            request = request.json(body);
        }
        request.send().with_context(|| context.to_string())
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
        let response = successful_response(self.send(method, path, body, context)?, context)?;
        let bytes = response
            .bytes()
            .with_context(|| format!("read {context} response"))?;
        decode_object_frames(&bytes).with_context(|| format!("decode {context} response"))
    }

    pub fn open(&self, view: &ViewId, request: &OpenRequest) -> anyhow::Result<OpenResponse> {
        let response: serde_json::Value = self.call(
            Method::POST,
            routes::vcs_open(view.as_str(), &self.owner, &self.repo),
            Some(request),
            "open native workspace",
        )?;
        let version = response
            .get("protocol_version")
            .and_then(|value| value.as_u64());
        if version != Some(u64::from(NATIVE_PROTOCOL_VERSION)) {
            anyhow::bail!(
                "Scope speaks native VCS protocol version {} but this CLI speaks version {NATIVE_PROTOCOL_VERSION}; upgrade the Scope CLI and retry",
                version.map_or_else(|| "unknown".to_string(), |version| version.to_string()),
            );
        }
        serde_json::from_value(response).context("parse open native workspace response")
    }

    pub fn sync(&self, view: &ViewId, request: &SyncRequest) -> anyhow::Result<SyncResponse> {
        self.call(
            Method::POST,
            routes::vcs_sync(view.as_str(), &self.owner, &self.repo),
            Some(request),
            "sync native workspace",
        )
    }

    pub fn prepare(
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

    pub fn apply(&self, view: &ViewId, request: &ApplyRequest) -> anyhow::Result<ApplyResponse> {
        self.call(
            Method::POST,
            routes::vcs_apply(view.as_str(), &self.owner, &self.repo),
            Some(request),
            "apply native push",
        )
    }

    pub fn slab(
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

    pub fn objects(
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
