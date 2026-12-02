use crate::api::{ApiSession, Bearer};
use crate::unix_now;
use crate::{
    api::{
        AuthenticatedSession, BrowserLoginExchangeRequest, BrowserLoginStartRequest,
        BrowserLoginStartResponse, CliExchangeGrantExchangeRequest, CliSessionTokenResponse,
        DeviceLoginPollResponse, DeviceLoginStartResponse, DeviceLoginStatus, api_url,
        cli_browser_login_exchange_path, cli_device_login_poll_path, cli_session_status,
        decode_json_response, display_user, http_client, revoke_cli_session, routes,
    },
    auth::{StoredCliSession, cached_cli_session},
    error::CliError,
};
use anyhow::{Context, bail};
use reqwest::{
    StatusCode,
    blocking::{Client, RequestBuilder, Response},
    header::RETRY_AFTER,
};
use std::{
    fs,
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    thread,
    time::Duration,
};

const UNSTATED_THROTTLE_WAIT_SECS: u64 = 2;
const EXCHANGE_TOKEN_THROTTLE_PATIENCE_SECS: u64 = 60;

struct Pacing<'a> {
    now_unix: &'a dyn Fn() -> u64,
    sleep: &'a dyn Fn(Duration),
}

const WALL_CLOCK: Pacing<'static> = Pacing {
    now_unix: &unix_now,
    sleep: &thread::sleep,
};

fn send_once_unthrottled(
    request: impl Fn() -> RequestBuilder,
    give_up_at_unix: u64,
    pacing: &Pacing<'_>,
) -> reqwest::Result<Response> {
    loop {
        let response = request().send()?;
        if response.status() != StatusCode::TOO_MANY_REQUESTS {
            return Ok(response);
        }
        let wait_secs = response
            .headers()
            .get(RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse::<u64>().ok())
            .unwrap_or(UNSTATED_THROTTLE_WAIT_SECS)
            .max(1);
        if (pacing.now_unix)().saturating_add(wait_secs) >= give_up_at_unix {
            return Ok(response);
        }
        (pacing.sleep)(Duration::from_secs(wait_secs));
    }
}

pub fn login(
    headless: bool,
    exchange: Option<String>,
    exchange_file: Option<&Path>,
) -> anyhow::Result<()> {
    let api_url = api_url()?;
    let client = http_client()?;
    let exchange_token = match exchange {
        Some(token) => Some(token),
        None => exchange_file.map(read_private_exchange_token).transpose()?,
    };
    if let Some(exchange_token) = exchange_token {
        let session = exchange_login(&client, &api_url, &exchange_token)?;
        return crate::execution::emit(
            "login",
            &session.user,
            vec![format!("Signed in as {}", display_user(&session.user))],
        );
    }

    let session = if headless {
        session_from_cache_or_login(&client, &api_url, device_login)?
    } else {
        session_from_cache_or_browser(&client, &api_url)?
    };
    crate::execution::emit(
        "login",
        &session.user,
        vec![format!("Signed in as {}", display_user(&session.user))],
    )
}

fn read_private_exchange_token(path: &Path) -> anyhow::Result<String> {
    let metadata = fs::symlink_metadata(path).context("inspect Scope exchange token file")?;
    if !metadata.file_type().is_file() {
        bail!("Scope exchange token path must be a regular file");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            bail!("Scope exchange token file must not be accessible by group or other users");
        }
    }
    let token = fs::read_to_string(path).context("read Scope exchange token file")?;
    let token = token.trim();
    if token.is_empty() {
        bail!("Scope exchange token file is empty");
    }
    Ok(token.to_string())
}

pub fn logout() -> anyhow::Result<()> {
    let api_url = api_url()?;
    let client = http_client()?;
    let credentials = StoredCliSession::open(&client, &api_url);
    if !credentials.holds_token()? {
        return crate::execution::emit(
            "logout",
            &serde_json::json!({"signed_out": true, "revoked": false}),
            vec!["Not signed in".to_string()],
        );
    }

    let revoked = match revoke_cli_session(credentials.api()) {
        Ok(()) => true,
        Err(error) => {
            eprintln!("Could not revoke the server session: {error}");
            false
        }
    };
    credentials.sign_out()?;
    crate::execution::emit(
        "logout",
        &serde_json::json!({"signed_out": true, "revoked": revoked}),
        vec!["Signed out".to_string()],
    )
}

pub fn whoami() -> anyhow::Result<()> {
    let api_url = api_url()?;
    let client = http_client()?;
    let Some(session) = cached_cli_session(&client, &api_url)? else {
        return Err(CliError::authentication("not signed in; run scope login").into());
    };
    crate::execution::emit("whoami", &session.user, vec![display_user(&session.user)])
}

pub fn session_from_cache_or_browser(
    client: &Client,
    api_url: &str,
) -> anyhow::Result<AuthenticatedSession> {
    session_from_cache_or_login(client, api_url, |client, api_url| {
        local_browser_login(client, api_url, None)
    })
}

pub fn session_from_cache_or_browser_with_progress(
    client: &Client,
    api_url: &str,
    progress: &crate::progress::PreparationProgress,
) -> anyhow::Result<AuthenticatedSession> {
    session_from_cache_or_login(client, api_url, |client, api_url| {
        local_browser_login(client, api_url, Some(progress))
    })
}

fn session_from_cache_or_login(
    client: &Client,
    api_url: &str,
    login: impl FnOnce(&Client, &str) -> anyhow::Result<AuthenticatedSession>,
) -> anyhow::Result<AuthenticatedSession> {
    if let Some(session) = cached_cli_session(client, api_url)? {
        return Ok(session);
    }
    if !crate::execution::interactive() {
        return Err(CliError::authentication("not signed in; run scope login in a terminal, or use scope login --exchange-file <private-file> for automation").into());
    }
    login(client, api_url)
}

fn local_browser_login(
    client: &Client,
    api_url: &str,
    progress: Option<&crate::progress::PreparationProgress>,
) -> anyhow::Result<AuthenticatedSession> {
    let listener = TcpListener::bind("127.0.0.1:0").context("bind local Scope login callback")?;
    listener
        .set_nonblocking(true)
        .context("configure local Scope login callback")?;
    let port = listener
        .local_addr()
        .context("read local Scope login callback address")?
        .port();
    let callback_url = format!("http://127.0.0.1:{port}/scope-cli-callback");
    let response = client
        .post(format!("{api_url}{}", routes::CLI_BROWSER_LOGIN))
        .json(&BrowserLoginStartRequest { callback_url })
        .send()
        .context("start browser login")?;
    let start: BrowserLoginStartResponse = decode_json_response(response, "start browser login")?;

    let _pause = progress.map(crate::progress::PreparationProgress::pause);
    eprintln!("Opening browser to sign in:");
    eprintln!("{}", start.authorization_url);
    if let Err(error) = webbrowser::open(&start.authorization_url) {
        eprintln!("Could not open browser automatically: {error}");
        eprintln!("Open the URL above to continue.");
    }

    let callback_code =
        wait_for_browser_callback(&listener, &start.request_id, start.expires_at_unix)?;
    let exchange = BrowserLoginExchangeRequest {
        request_secret: start.request_secret,
        callback_code,
    };
    let response = send_once_unthrottled(
        || {
            client
                .post(format!(
                    "{api_url}{}",
                    cli_browser_login_exchange_path(&start.request_id)
                ))
                .json(&exchange)
        },
        start.expires_at_unix,
        &WALL_CLOCK,
    )
    .context("exchange browser login")?;
    let exchanged: CliSessionTokenResponse =
        decode_json_response(response, "exchange browser login")?;
    signed_in_session(
        client,
        api_url,
        exchanged.session_token,
        "completed login did not create a valid CLI session",
    )
}

fn exchange_login(
    client: &Client,
    api_url: &str,
    exchange_token: &str,
) -> anyhow::Result<AuthenticatedSession> {
    let exchange = CliExchangeGrantExchangeRequest {
        exchange_token: exchange_token.to_string(),
    };
    let response = send_once_unthrottled(
        || {
            client
                .post(format!("{api_url}{}", routes::CLI_EXCHANGE_GRANTS_EXCHANGE))
                .json(&exchange)
        },
        unix_now().saturating_add(EXCHANGE_TOKEN_THROTTLE_PATIENCE_SECS),
        &WALL_CLOCK,
    )
    .context("exchange Scope login token")?;
    let exchanged: CliSessionTokenResponse =
        decode_json_response(response, "exchange Scope login token")?;
    signed_in_session(
        client,
        api_url,
        exchanged.session_token,
        "exchange token did not create a valid CLI session",
    )
}

fn device_login(client: &Client, api_url: &str) -> anyhow::Result<AuthenticatedSession> {
    let response = client
        .post(format!("{api_url}{}", routes::CLI_DEVICE_LOGIN))
        .send()
        .context("start browser login")?;
    let start: DeviceLoginStartResponse = decode_json_response(response, "start browser login")?;

    eprintln!("Open this URL to sign in:");
    eprintln!("{}", start.verification_url);
    eprintln!("Code: {}", format_user_code(&start.user_code));

    loop {
        if unix_now() >= start.expires_at_unix {
            bail!("browser login expired");
        }
        thread::sleep(Duration::from_secs(start.poll_interval_secs.max(1)));
        let response = send_once_unthrottled(
            || {
                client.post(format!(
                    "{api_url}{}",
                    cli_device_login_poll_path(&start.device_code)
                ))
            },
            start.expires_at_unix,
            &WALL_CLOCK,
        )
        .context("poll browser login")?;
        let poll: DeviceLoginPollResponse = decode_json_response(response, "poll browser login")?;

        if matches!(poll.status, DeviceLoginStatus::Complete) {
            let token = poll
                .session_token
                .context("completed login missing token")?;
            return signed_in_session(
                client,
                api_url,
                token,
                "completed login did not create a valid CLI session",
            );
        }
    }
}

fn signed_in_session(
    client: &Client,
    api_url: &str,
    token: String,
    missing_session: &'static str,
) -> anyhow::Result<AuthenticatedSession> {
    let status = cli_session_status(ApiSession::new(client, api_url, Bearer::Issued(&token)))?
        .context(missing_session)?;
    let credentials = StoredCliSession::open(client, api_url);
    credentials.sign_in(&token)?;
    Ok(AuthenticatedSession {
        credentials,
        user: status.user,
    })
}

fn wait_for_browser_callback(
    listener: &TcpListener,
    expected_request_id: &str,
    expires_at_unix: u64,
) -> anyhow::Result<String> {
    eprintln!("Waiting for browser confirmation...");
    loop {
        if unix_now() >= expires_at_unix {
            bail!("browser login expired");
        }
        match listener.accept() {
            Ok((mut stream, _)) => match read_browser_callback(&mut stream, expected_request_id) {
                Ok(callback_code) => {
                    write_browser_callback_response(
                        &mut stream,
                        "200 OK",
                        "Scope CLI sign-in complete. You can close this tab.",
                    );
                    return Ok(callback_code);
                }
                Err(error) => {
                    write_browser_callback_response(
                        &mut stream,
                        "400 Bad Request",
                        "Scope CLI sign-in failed. Return to your terminal and try again.",
                    );
                    eprintln!("Ignoring invalid browser callback: {error}");
                }
            },
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(100));
            }
            Err(error) => return Err(error).context("accept local Scope login callback"),
        }
    }
}

fn read_browser_callback(
    stream: &mut TcpStream,
    expected_request_id: &str,
) -> anyhow::Result<String> {
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .context("configure local Scope login callback timeout")?;
    let request_line = read_http_request_line(stream)?;
    let mut parts = request_line.split_whitespace();
    if parts
        .next()
        .context("local Scope login callback missing method")?
        != "GET"
    {
        bail!("local Scope login callback must use GET");
    }
    let target = parts
        .next()
        .context("local Scope login callback missing path")?;
    browser_callback_code_from_target(target, expected_request_id)
}

fn read_http_request_line(stream: &mut impl Read) -> anyhow::Result<String> {
    let mut request = Vec::with_capacity(512);
    let mut chunk = [0_u8; 256];
    loop {
        if request.len() > 4096 {
            bail!("local Scope login callback request line is too large");
        }
        if let Some(line_end) = request.iter().position(|byte| *byte == b'\n') {
            let line = String::from_utf8_lossy(&request[..line_end])
                .trim_end_matches('\r')
                .to_string();
            if line.is_empty() {
                bail!("local Scope login callback was empty");
            }
            return Ok(line);
        }

        match stream.read(&mut chunk) {
            Ok(0) => bail!("local Scope login callback closed before request line"),
            Ok(byte_count) => request.extend_from_slice(&chunk[..byte_count]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                bail!("local Scope login callback timed out")
            }
            Err(error) => return Err(error).context("read local Scope login callback"),
        }
    }
}

fn browser_callback_code_from_target(
    target: &str,
    expected_request_id: &str,
) -> anyhow::Result<String> {
    let url = if target.starts_with("http://") {
        reqwest::Url::parse(target)
    } else {
        reqwest::Url::parse(&format!("http://127.0.0.1{target}"))
    }
    .context("parse local Scope login callback URL")?;
    if url.path() != "/scope-cli-callback" {
        bail!("local Scope login callback used an unexpected path");
    }

    let mut request_id = None;
    let mut callback_code = None;
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "request_id" => request_id = Some(value.into_owned()),
            "code" => callback_code = Some(value.into_owned()),
            _ => {}
        }
    }
    if request_id.as_deref() != Some(expected_request_id) {
        bail!("local Scope login callback request id did not match");
    }
    callback_code.context("local Scope login callback missing code")
}

fn write_browser_callback_response(stream: &mut TcpStream, status: &str, message: &str) {
    let body = format!("<!doctype html><title>Scope CLI</title><p>{message}</p>");
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes()).ok();
    stream.flush().ok();
}

fn format_user_code(code: &str) -> String {
    code.as_bytes()
        .chunks(4)
        .map(|chunk| String::from_utf8_lossy(chunk).to_string())
        .collect::<Vec<_>>()
        .join("-")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    fn serve_statuses(
        answers: Vec<(u16, Option<&'static str>)>,
    ) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            for (status, retry_after) in answers {
                let (mut stream, _) = listener.accept().unwrap();
                crate::test_support::read_http_request(&mut stream).unwrap();
                let retry_after = retry_after
                    .map(|seconds| format!("retry-after: {seconds}\r\n"))
                    .unwrap_or_default();
                write!(
                    stream,
                    "HTTP/1.1 {status} Status\r\n{retry_after}content-length: 0\r\nconnection: close\r\n\r\n"
                )
                .unwrap();
            }
        });
        (format!("http://{address}"), server)
    }

    #[test]
    fn a_throttled_login_call_waits_as_told_and_retries_until_the_login_would_expire() {
        let client = http_client().unwrap();
        let now = Cell::new(1_000);
        let waits = RefCell::new(Vec::new());
        let pacing = Pacing {
            now_unix: &|| now.get(),
            sleep: &|wait| {
                waits.borrow_mut().push(wait.as_secs());
                now.set(now.get() + wait.as_secs());
            },
        };

        let (url, server) = serve_statuses(vec![(429, Some("7")), (429, None), (200, None)]);
        let answered = send_once_unthrottled(|| client.post(&url), 1_100, &pacing).unwrap();
        server.join().unwrap();
        assert_eq!(answered.status(), StatusCode::OK);
        assert_eq!(*waits.borrow(), [7, UNSTATED_THROTTLE_WAIT_SECS]);

        waits.borrow_mut().clear();
        let (url, server) = serve_statuses(vec![(429, Some("30")), (429, Some("30"))]);
        let expiring = now.get() + 45;
        let refused = send_once_unthrottled(|| client.post(&url), expiring, &pacing).unwrap();
        server.join().unwrap();
        assert_eq!(refused.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(*waits.borrow(), [30]);
    }

    #[cfg(unix)]
    #[test]
    fn exchange_token_file_must_be_private() {
        use crate::test_support::TempDir;
        use std::os::unix::fs::PermissionsExt;

        let temp = TempDir::new("exchange-token-file");
        let path = temp.path().join("exchange-token");
        fs::write(&path, "scope_otc_test\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            read_private_exchange_token(&path).unwrap(),
            "scope_otc_test"
        );
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_private_exchange_token(&path).is_err());
    }

    #[test]
    fn browser_callback_target_rejects_mismatched_request() {
        assert!(
            browser_callback_code_from_target(
                "/scope-cli-callback?request_id=cli_browser_other&code=scope_callback_456",
                "cli_browser_123"
            )
            .is_err()
        );
    }

    #[test]
    fn browser_callback_reader_accepts_split_request_line() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let writer = thread::spawn(move || {
            let mut stream = TcpStream::connect(address).unwrap();
            stream
                .write_all(b"GET /scope-cli-callback?request_id=cli_browser_123")
                .unwrap();
            thread::sleep(Duration::from_millis(25));
            stream
                .write_all(b"&code=scope_callback_456 HTTP/1.1\r\nHost: localhost\r\n\r\n")
                .unwrap();
        });

        let (mut stream, _) = listener.accept().unwrap();
        assert_eq!(
            read_browser_callback(&mut stream, "cli_browser_123").unwrap(),
            "scope_callback_456"
        );
        writer.join().unwrap();
    }

    #[test]
    fn interrupted_callback_reads_are_retried() {
        struct InterruptedOnce<'a> {
            interrupted: bool,
            request: &'a [u8],
        }
        impl Read for InterruptedOnce<'_> {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                if !self.interrupted {
                    self.interrupted = true;
                    return Err(io::ErrorKind::Interrupted.into());
                }
                self.request.read(buffer)
            }
        }

        let mut stream = InterruptedOnce {
            interrupted: false,
            request: b"GET /scope-cli-callback?request_id=cli_1&code=scope_2 HTTP/1.1\r\n",
        };
        assert_eq!(
            read_http_request_line(&mut stream).unwrap(),
            "GET /scope-cli-callback?request_id=cli_1&code=scope_2 HTTP/1.1"
        );
    }
}
