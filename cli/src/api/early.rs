use super::{ApiSession, AuthenticatedRequest, Bearer};
use crate::auth::settled_cli_token;
use reqwest::{
    Method, Url,
    blocking::{Client, Request, Response},
};
use std::{
    sync::{Mutex, PoisonError},
    thread::{Builder, JoinHandle},
};

type Answer = JoinHandle<reqwest::Result<Response>>;

struct EarlyRead {
    url: Url,
    token: String,
    answer: Answer,
}

#[derive(Default)]
struct Asked {
    planning: Option<JoinHandle<Vec<EarlyRead>>>,
    reads: Vec<EarlyRead>,
}

#[derive(Default)]
pub struct EarlyReads(Mutex<Asked>);

impl EarlyReads {
    pub(crate) fn ask(
        client: &Client,
        api_url: &str,
        plan: impl for<'a> FnOnce(ApiSession<'a>) -> Vec<AuthenticatedRequest<'a>> + Send + 'static,
    ) -> Self {
        let Some(token) = settled_cli_token(api_url) else {
            return Self::default();
        };
        let (client, api_url) = (client.clone(), api_url.to_string());
        let planning = Builder::new().spawn(move || {
            let api = ApiSession::new(&client, &api_url, Bearer::Issued(&token));
            plan(api).into_iter().filter_map(start).collect()
        });
        Self(Mutex::new(Asked {
            planning: planning.ok(),
            reads: Vec::new(),
        }))
    }

    pub(super) fn add(&self, question: AuthenticatedRequest<'_>) {
        if let Some(read) = start(question) {
            self.with(|asked| asked.reads.push(read));
        }
    }

    pub(super) fn answer(
        &self,
        request: &Request,
        token: &str,
    ) -> Option<reqwest::Result<Response>> {
        if request.method() != Method::GET {
            return None;
        }
        let read = self.with(|asked| {
            if let Some(planning) = asked.planning.take() {
                asked.reads.extend(planning.join().unwrap_or_default());
            }
            let matches = |read: &EarlyRead| read.url == *request.url() && read.token == token;
            let index = asked.reads.iter().position(matches)?;
            Some(asked.reads.swap_remove(index))
        })?;
        read.answer.join().ok()
    }

    fn with<R>(&self, act: impl FnOnce(&mut Asked) -> R) -> R {
        act(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

fn start(question: AuthenticatedRequest<'_>) -> Option<EarlyRead> {
    let token = question.bearer.current().ok()?;
    let (client, request) = question.builder.bearer_auth(&token).build_split();
    let request = request.ok()?;
    let url = request.url().clone();
    let answer = Builder::new().spawn(move || client.execute(request)).ok()?;
    Some(EarlyRead { url, token, answer })
}
