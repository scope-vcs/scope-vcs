use super::{FakeGitHub, GITHUB_FULL_NAME, Hit, paged, reply};
use axum::{Router, response::Response, routing::get};
use serde_json::{Map, Value, json};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

pub(crate) struct FakeAuthor {
    pub(crate) rest: Value,
    pub(crate) graphql: Value,
}

struct FakeIssue {
    title: String,
    comments: Vec<FakeAuthor>,
}

#[derive(Default)]
pub(crate) struct FakeIssues {
    open: Mutex<Vec<FakeIssue>>,
    pub(crate) graphql_answers: Mutex<VecDeque<Response>>,
    pub(crate) hidden_from_graphql: Mutex<Option<(usize, usize)>>,
    pub(crate) graphql_reads: Mutex<Vec<usize>>,
    pub(crate) single_reads: Mutex<Vec<usize>>,
}

pub(crate) fn github_user(id: u64, login: &str) -> FakeAuthor {
    let avatar = format!("https://avatars.githubusercontent.com/u/{id}");
    FakeAuthor {
        rest: json!({ "id": id, "login": login, "type": "User", "avatar_url": format!("{avatar}?v=4") }),
        graphql: json!({
            "__typename": "User", "login": login, "databaseId": id,
            "avatarUrl": format!("{avatar}?u=3d98d281c9562b8c&v=4"),
        }),
    }
}

impl FakeIssues {
    pub(crate) fn open(&self, title: &str, comments: Vec<FakeAuthor>) {
        self.open.lock().unwrap().push(FakeIssue {
            title: title.to_string(),
            comments,
        });
    }

    pub(super) fn comments(&self, number: usize) -> Option<Vec<Value>> {
        let open = self.open.lock().unwrap();
        let issue = open.get(number.checked_sub(1)?)?;
        self.single_reads.lock().unwrap().push(number);
        let comments = issue.comments.iter().enumerate();
        let comments = comments.map(|(index, author)| {
            json!({
                "id": comment_id(number, index),
                "user": author.rest,
                "body": comment_body(number, index),
                "html_url": comment_url(number, index),
                "created_at": "2026-10-20T12:00:00Z",
            })
        });
        Some(comments.collect())
    }

    pub(super) fn graphql(&self, query: &str) -> Response {
        if let Some(answer) = self.graphql_answers.lock().unwrap().pop_front() {
            return answer;
        }
        let open = self.open.lock().unwrap();
        let hidden = *self.hidden_from_graphql.lock().unwrap();
        let numbers = query
            .split("issue(number: ")
            .skip(1)
            .map(|rest| rest.split(')').next().unwrap().parse::<usize>().unwrap())
            .collect::<Vec<_>>();
        self.graphql_reads.lock().unwrap().push(numbers.len());
        let issues = numbers.into_iter().map(|number| {
            let comments = open[number - 1].comments.iter().enumerate();
            let nodes = comments
                .take(100)
                .filter(|(index, _)| hidden != Some((number, *index)))
                .map(|(index, author)| {
                    json!({
                        "fullDatabaseId": comment_id(number, index).to_string(),
                        "author": author.graphql,
                        "body": comment_body(number, index),
                        "url": comment_url(number, index),
                        "createdAt": "2026-10-20T12:00:00Z",
                    })
                })
                .collect::<Vec<_>>();
            (
                format!("i{number}"),
                json!({ "comments": { "nodes": nodes } }),
            )
        });
        let repository = issues.collect::<Map<_, _>>();
        reply(json!({ "data": { "repository": repository } }))
    }
}

fn comment_id(number: usize, index: usize) -> usize {
    number * 1_000 + index
}

pub(crate) fn comment_body(number: usize, index: usize) -> String {
    format!("Comment {index} on issue {number}")
}

fn comment_url(number: usize, index: usize) -> String {
    let id = comment_id(number, index);
    format!("https://github.com/{GITHUB_FULL_NAME}/issues/{number}#issuecomment-{id}")
}

pub(super) fn routes() -> Router<Arc<FakeGitHub>> {
    Router::new().route("/repos/{owner}/{name}/issues", get(open_issues))
}

async fn open_issues(h: Hit) -> Response {
    let open = h.fake.issues.open.lock().unwrap();
    let issues = open.iter().enumerate().map(|(index, issue)| {
        let number = index + 1;
        json!({
            "number": number,
            "title": issue.title,
            "body": null,
            "user": github_user(5, "asker").rest,
            "html_url": format!("https://github.com/{GITHUB_FULL_NAME}/issues/{number}"),
            "created_at": "2026-10-20T12:00:00Z",
            "comments": issue.comments.len(),
        })
    });
    reply(paged(
        issues,
        h.number_or("page", 1),
        h.number_or("per_page", 30),
    ))
}
