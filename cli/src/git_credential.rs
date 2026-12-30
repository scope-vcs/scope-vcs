use crate::{
    api::{api_url, http_client},
    auth::{StoredCliSession, git_session_token},
};
use anyhow::Context;
use scope_domain::views::ViewId;
use std::io::{self, BufRead, Write};

#[derive(Default)]
struct GitCredentialRequest {
    protocol: Option<String>,
    host: Option<String>,
    path: Option<String>,
    password: Option<String>,
    before_first_request: bool,
    git_remembers_answers: bool,
    already_asked_early: bool,
}

const ASK_AGAIN_AFTER_REFUSAL: &str = "capability[]=authtype\ncapability[]=state\nauthtype=Basic\ncredential=c2NvcGU6\nstate[]=scope:asked-early\ncontinue=1\n\n";

pub fn run_git_credential(operation: &str) -> anyhow::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    write_git_credential_response(operation, stdin.lock(), stdout.lock())
}

fn write_git_credential_response(
    operation: &str,
    reader: impl BufRead,
    writer: impl Write,
) -> anyhow::Result<()> {
    let open_session = || {
        let api_url = api_url()?;
        anyhow::Ok(StoredCliSession::open(&http_client(&api_url)?, &api_url))
    };
    write_git_credential_response_with(
        operation,
        reader,
        writer,
        || git_session_token(&open_session()?),
        |rejected| open_session()?.revalidate_rejected(rejected),
    )
}

fn write_git_credential_response_with(
    operation: &str,
    reader: impl BufRead,
    mut writer: impl Write,
    read_token: impl FnOnce() -> anyhow::Result<Option<String>>,
    reject_token: impl FnOnce(&str) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let request = parse_git_credential_request(reader)?;
    if !is_scope_authenticated_view_request(&request) {
        return Ok(());
    }
    match (operation, request.password.as_deref()) {
        ("get", _) => {}
        ("erase", Some(rejected)) => return reject_token(rejected),
        _ => return Ok(()),
    }
    let session_token = read_token();
    let asked_early = request.before_first_request
        && request.git_remembers_answers
        && !request.already_asked_early;
    if asked_early && !matches!(session_token, Ok(Some(_))) {
        return writer
            .write_all(ASK_AGAIN_AFTER_REFUSAL.as_bytes())
            .context("ask Git to contact Scope first");
    }
    let Some(session_token) = session_token? else {
        return Ok(());
    };

    writeln!(writer, "username=scope").context("write Git credential username")?;
    writeln!(writer, "password={session_token}").context("write Git credential password")?;
    writeln!(writer).context("finish Git credential response")?;
    Ok(())
}

fn parse_git_credential_request(reader: impl BufRead) -> anyhow::Result<GitCredentialRequest> {
    let mut request = GitCredentialRequest::default();
    for line in reader.lines() {
        let line = line.context("read Git credential request")?;
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            break;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key {
            "protocol" => request.protocol = Some(value.to_string()),
            "host" => request.host = Some(value.to_string()),
            "path" => request.path = Some(value.to_string()),
            "password" => request.password = Some(value.to_string()),
            "capability[]" => request.git_remembers_answers |= value == "state",
            "wwwauth[]" => request.before_first_request = value == "Basic",
            "state[]" => request.already_asked_early |= value == "scope:asked-early",
            _ => {}
        }
    }
    Ok(request)
}

fn is_scope_authenticated_view_request(request: &GitCredentialRequest) -> bool {
    if !matches!(request.protocol.as_deref(), Some("http" | "https")) {
        return false;
    }
    if request
        .host
        .as_deref()
        .is_none_or(|host| host.trim().is_empty())
    {
        return false;
    }
    let Some(path) = request.path.as_deref() else {
        return false;
    };
    let path = format!("/{}", path.trim_start_matches('/'));
    let Some((_, view_path)) = path.split_once("/git/") else {
        return false;
    };
    let mut segments = view_path.split('/').filter(|segment| !segment.is_empty());
    segments
        .next()
        .is_some_and(|view| ViewId::parse(view).is_ok())
        && segments.take(2).count() == 2
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn request_for(path: &str) -> GitCredentialRequest {
        GitCredentialRequest {
            protocol: Some("https".to_string()),
            host: Some("scope.example:8443".to_string()),
            path: Some(path.to_string()),
            password: None,
            ..Default::default()
        }
    }

    #[test]
    fn credentials_are_offered_for_every_view() {
        for path in [
            "git/public/adam/repo",
            "git/private/adam/repo",
            "git/agent/adam/repo",
            "api/git/private/adam/repo",
        ] {
            assert!(
                is_scope_authenticated_view_request(&request_for(path)),
                "{path}"
            );
        }
    }

    #[test]
    fn credentials_ignore_invalid_or_incomplete_paths() {
        for path in [
            "git/private/adam",
            "git/Agent/adam/repo",
            "other/private/adam/repo",
        ] {
            assert!(
                !is_scope_authenticated_view_request(&request_for(path)),
                "{path}"
            );
        }
    }

    #[test]
    fn write_git_credential_response_ignores_non_get_operations() {
        let mut output = Vec::new();
        write_git_credential_response_with(
            "store",
            Cursor::new("protocol=https\nhost=scope.example\npath=git/private/adam/repo\n\n"),
            &mut output,
            || panic!("store must not read a token"),
            |_| panic!("store must not reject a token"),
        )
        .unwrap();

        assert!(output.is_empty());
    }

    #[test]
    fn only_the_first_early_question_is_told_to_ask_again() {
        for (hint, asks_again) in [
            ("capability[]=state\nwwwauth[]=Basic\n", true),
            (
                "capability[]=state\nwwwauth[]=Basic\nstate[]=scope:asked-early\n",
                false,
            ),
            (
                "capability[]=state\nwwwauth[]=Basic realm=\"Scope Git\"\n",
                false,
            ),
            ("wwwauth[]=Basic\n", false),
        ] {
            let mut output = Vec::new();
            write_git_credential_response_with(
                "get",
                Cursor::new(format!(
                    "protocol=https\nhost=scope.example\npath=git/private/adam/repo\n{hint}\n"
                )),
                &mut output,
                || Ok(None),
                |_| panic!("get must not reject a token"),
            )
            .unwrap();
            let expected = if asks_again {
                ASK_AGAIN_AFTER_REFUSAL
            } else {
                ""
            };
            assert_eq!(String::from_utf8(output).unwrap(), expected, "{hint}");
        }
    }

    #[test]
    fn get_returns_the_stored_session() {
        let mut output = Vec::new();
        write_git_credential_response_with(
            "get",
            Cursor::new("protocol=https\nhost=git.scope.example\npath=git/private/adam/repo\n\n"),
            &mut output,
            || Ok(Some("scope_cli_secret".to_string())),
            |_| panic!("get must not reject a token"),
        )
        .unwrap();

        assert_eq!(
            String::from_utf8(output).unwrap(),
            "username=scope\npassword=scope_cli_secret\n\n"
        );
    }
}
