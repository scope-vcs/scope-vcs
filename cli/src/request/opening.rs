use super::{
    PreparedRequestCommand,
    args::{RequestCommand, RequestTargetArgs},
    local, queue,
};
use crate::{
    api::{ApiSession, AuthenticatedRequest, EarlyReads, QueuePageQuery, RequestTarget, routes},
    git_repo::{GitRepo, GitSnapshot},
};
use reqwest::blocking::Client;
use scope_api_contract::RequestQueueSection;

type RequestRoute = fn(&str, &str, &str) -> String;

enum About {
    Request {
        selector: Option<String>,
        routes: &'static [RequestRoute],
    },
    Queue {
        section: Option<RequestQueueSection>,
        search: Option<String>,
        limit: u32,
    },
}

struct Opening {
    remote: Option<String>,
    about: About,
}

impl PreparedRequestCommand {
    pub fn ask_early(&self, client: &Client, api_url: &str) -> EarlyReads {
        let opening = Opening::of(&self.args.command).filter(|_| self.native.is_none());
        let Some(opening) = opening else {
            return EarlyReads::default();
        };
        let git_repo = self.git_repo.clone();
        EarlyReads::ask(client, api_url, move |api| {
            opening
                .questions(git_repo.as_ref(), api)
                .unwrap_or_default()
        })
    }
}

impl Opening {
    fn of(command: &RequestCommand) -> Option<Self> {
        if let RequestCommand::List(args) = command {
            return Some(Self {
                remote: args.remote.clone(),
                about: About::Queue {
                    section: args.section.map(Into::into),
                    search: args.search.clone(),
                    limit: args.limit,
                },
            });
        }
        let (target, routes): (RequestTargetArgs, &[RequestRoute]) =
            if let RequestCommand::Show(args) = command {
                (args.clone().into(), &[routes::repo_request_state])
            } else if let RequestCommand::Ci(args) = command
                && !args.approve
            {
                let routes: &[RequestRoute] = &[routes::repo_request, routes::repo_request_checks];
                (args.target.clone().into(), routes)
            } else if let RequestCommand::Push(args) = command {
                (args.target.clone(), &[routes::repo_request])
            } else if let RequestCommand::Status(target) = command {
                (target.clone(), &[routes::repo_request])
            } else {
                return None;
            };
        Some(Self {
            remote: target.remote,
            about: About::Request {
                selector: target.request,
                routes,
            },
        })
    }

    fn questions<'a>(
        self,
        git_repo: Option<&GitRepo>,
        api: ApiSession<'a>,
    ) -> anyhow::Result<Vec<AuthenticatedRequest<'a>>> {
        let checkout = git_repo.map(GitSnapshot::read).transpose()?;
        let target = crate::context::resolve_repository(
            checkout.as_ref(),
            api.base_url,
            self.remote.as_deref(),
        )?;
        let mut questions = vec![api.get(routes::repo(&target.owner, &target.repo))];
        match self.about {
            About::Request { selector, routes } => {
                if let Some(id) = local::known_request_id(checkout.as_ref(), &target, selector) {
                    let request = RequestTarget {
                        owner: &target.owner,
                        repo: &target.repo,
                        request_id: &id,
                    };
                    questions.extend(routes.iter().map(|route| api.get(request.route(*route))));
                }
            }
            About::Queue {
                section,
                search,
                limit,
            } => questions.extend(queue::sections(section).into_iter().map(|section| {
                api.get(routes::repo_request_queue(&target.owner, &target.repo))
                    .query(&QueuePageQuery {
                        section,
                        search: search.as_deref(),
                        cursor: None,
                        limit,
                    })
            })),
        }
        Ok(questions)
    }
}
