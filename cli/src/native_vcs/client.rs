use crate::api::{ApiSession, decode_json_response, http_client_builder};
use anyhow::Context;
use reqwest::{Method, blocking::Client};
use scope_api_contract::routes;
use scope_domain::views::{ViewId, ZoneId};
use scope_vcs::{
    ApplyRequest, ApplyResponse, OpenRequest, OpenResponse, PrepareRequest, PrepareResponse,
    SlabObjectsResponse, SyncRequest, SyncResponse,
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

    fn call<B: Serialize, R: DeserializeOwned>(
        &self,
        method: Method,
        path: String,
        body: Option<&B>,
        context: &str,
    ) -> anyhow::Result<R> {
        self.round_trips.fetch_add(1, Ordering::Relaxed);
        let mut request = self
            .api
            .client
            .request(method, format!("{}{}", self.api.base_url, path))
            .bearer_auth(self.api.bearer.current()?);
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().with_context(|| context.to_string())?;
        decode_json_response(response, context)
    }

    pub fn open(&self, view: &ViewId, request: &OpenRequest) -> anyhow::Result<OpenResponse> {
        self.call(
            Method::POST,
            routes::vcs_open(view.as_str(), &self.owner, &self.repo),
            Some(request),
            "open native workspace",
        )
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
    ) -> anyhow::Result<SlabObjectsResponse> {
        self.call::<(), _>(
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
}
