use crate::api::{
    ApiSession, AuthenticatedSession, Bearer, CliSessionRotation, cli_session_status,
    rotate_cli_session,
};
use crate::error::CliError;
use anyhow::Context;
#[cfg(any(target_os = "macos", windows))]
use keyring_core::{Entry, Error as KeyringError};
use reqwest::blocking::Client;
use scope_domain::account::cli_auth::{CLI_SESSION_TOKEN_SECRET_BYTES, CliSessionSecret};
#[cfg(any(target_os = "macos", windows))]
use std::sync::Once;
use std::{
    env,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
#[cfg(not(any(target_os = "macos", windows)))]
use std::{
    io::{self, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
};

#[cfg(any(target_os = "macos", windows))]
const KEYCHAIN_SERVICE: &str = "scope-vcs";
#[cfg(any(target_os = "macos", windows))]
static SET_CREDENTIAL_STORE: Once = Once::new();

#[derive(Clone, Copy)]
pub(crate) enum TokenSlot {
    Current,
    Pending,
}

pub(crate) trait SessionTokenSlots: Send + Sync {
    fn read(&self, slot: TokenSlot) -> anyhow::Result<Option<String>>;
    fn write(&self, slot: TokenSlot, token: &str) -> anyhow::Result<()>;
    fn delete(&self, slot: TokenSlot) -> anyhow::Result<()>;
    fn lock_rotation(&self) -> anyhow::Result<fs::File>;
}

struct OsSessionTokens {
    api_url: String,
}

impl OsSessionTokens {
    fn key(&self, slot: TokenSlot) -> String {
        let key = session_storage_key(&self.api_url);
        match slot {
            TokenSlot::Current => key,
            TokenSlot::Pending => format!("{key}.pending"),
        }
    }
}

impl SessionTokenSlots for OsSessionTokens {
    fn read(&self, slot: TokenSlot) -> anyhow::Result<Option<String>> {
        read_token_entry(&self.key(slot))
    }

    fn write(&self, slot: TokenSlot, token: &str) -> anyhow::Result<()> {
        write_token_entry(&self.key(slot), token)
    }

    fn delete(&self, slot: TokenSlot) -> anyhow::Result<()> {
        delete_token_entry(&self.key(slot))
    }

    fn lock_rotation(&self) -> anyhow::Result<fs::File> {
        locked_file(&sessions_dir()?.join(format!("{}.lock", self.key(TokenSlot::Current))))
    }
}

#[derive(Clone)]
pub struct StoredCliSession {
    client: Client,
    api_url: String,
    tokens: Arc<dyn SessionTokenSlots>,
}

impl StoredCliSession {
    pub fn open(client: &Client, api_url: &str) -> Self {
        Self::with_slots(
            client,
            api_url,
            Arc::new(OsSessionTokens {
                api_url: api_url.to_string(),
            }),
        )
    }

    pub(crate) fn with_slots(
        client: &Client,
        api_url: &str,
        tokens: Arc<dyn SessionTokenSlots>,
    ) -> Self {
        Self {
            client: client.clone(),
            api_url: api_url.to_string(),
            tokens,
        }
    }

    pub fn api(&self) -> ApiSession<'_> {
        ApiSession::new(&self.client, &self.api_url, self.bearer())
    }

    pub fn bearer(&self) -> Bearer<'_> {
        Bearer::Stored(self)
    }

    pub fn current_token(&self) -> anyhow::Result<String> {
        self.stored_token()?
            .ok_or_else(|| CliError::authentication("not signed in; run scope login").into())
    }

    pub fn stored_token(&self) -> anyhow::Result<Option<String>> {
        if self.tokens.read(TokenSlot::Pending)?.is_some() {
            let _rotation = self.tokens.lock_rotation()?;
            self.settle_pending_rotation()?;
        }
        self.tokens.read(TokenSlot::Current)
    }

    pub fn holds_token(&self) -> anyhow::Result<bool> {
        Ok(self.tokens.read(TokenSlot::Current)?.is_some())
    }

    pub fn sign_in(&self, token: &str) -> anyhow::Result<()> {
        let _rotation = self.tokens.lock_rotation()?;
        self.tokens.delete(TokenSlot::Pending)?;
        self.tokens.write(TokenSlot::Current, token)
    }

    pub fn sign_out(&self) -> anyhow::Result<()> {
        let _rotation = self.tokens.lock_rotation()?;
        self.tokens.delete(TokenSlot::Pending)?;
        self.tokens.delete(TokenSlot::Current)
    }

    fn forget(&self, token: &str) -> anyhow::Result<()> {
        let _rotation = self.tokens.lock_rotation()?;
        if self.tokens.read(TokenSlot::Current)?.as_deref() == Some(token) {
            self.tokens.delete(TokenSlot::Current)?;
        }
        Ok(())
    }

    fn rotate(&self, presented: &str) -> anyhow::Result<()> {
        let _rotation = self.tokens.lock_rotation()?;
        if self.tokens.read(TokenSlot::Pending)?.is_some() {
            return self.settle_pending_rotation();
        }
        if self.tokens.read(TokenSlot::Current)?.as_deref() != Some(presented) {
            return Ok(());
        }
        let proposed = new_session_token()?;
        self.tokens.write(TokenSlot::Pending, &proposed)?;
        self.apply_rotation(presented, &proposed)
    }

    fn settle_pending_rotation(&self) -> anyhow::Result<()> {
        let Some(pending) = self.tokens.read(TokenSlot::Pending)? else {
            return Ok(());
        };
        if cli_session_status(self.issued(&pending))?.is_some() {
            return self.adopt(&pending);
        }
        let Some(current) = self.tokens.read(TokenSlot::Current)? else {
            return self.tokens.delete(TokenSlot::Pending);
        };
        self.apply_rotation(&current, &pending)
    }

    fn apply_rotation(&self, presented: &str, proposed: &str) -> anyhow::Result<()> {
        match rotate_cli_session(self.issued(presented), proposed)? {
            CliSessionRotation::Applied => self.adopt(proposed),
            CliSessionRotation::NotApplied => self.tokens.delete(TokenSlot::Pending),
            CliSessionRotation::SignedOut => {
                self.tokens.delete(TokenSlot::Pending)?;
                self.tokens.delete(TokenSlot::Current)
            }
        }
    }

    fn adopt(&self, token: &str) -> anyhow::Result<()> {
        self.tokens.write(TokenSlot::Current, token)?;
        self.tokens.delete(TokenSlot::Pending)
    }

    fn issued<'a>(&'a self, token: &'a str) -> ApiSession<'a> {
        ApiSession::new(&self.client, &self.api_url, Bearer::Issued(token))
    }
}

pub fn cached_cli_session(
    client: &Client,
    api_url: &str,
) -> anyhow::Result<Option<AuthenticatedSession>> {
    validated_session(StoredCliSession::open(client, api_url))
}

fn validated_session(
    credentials: StoredCliSession,
) -> anyhow::Result<Option<AuthenticatedSession>> {
    let Some(token) = credentials.stored_token()? else {
        return Ok(None);
    };
    let Some(status) = cli_session_status(credentials.issued(&token))? else {
        credentials.forget(&token)?;
        return Ok(None);
    };
    if status.token_rotation_due {
        credentials.rotate(&token)?;
        if !credentials.holds_token()? {
            return Ok(None);
        }
    }
    Ok(Some(AuthenticatedSession {
        credentials,
        user: status.user,
    }))
}

fn new_session_token() -> anyhow::Result<String> {
    let mut bytes = [0_u8; CLI_SESSION_TOKEN_SECRET_BYTES];
    getrandom::fill(&mut bytes)
        .map_err(|error| anyhow::anyhow!("generate Scope CLI session token: {error}"))?;
    Ok(CliSessionSecret::from_random_bytes(bytes).into_string())
}

fn locked_file(path: &Path) -> anyhow::Result<fs::File> {
    let parent = path
        .parent()
        .context("Scope CLI session lock path has no parent directory")?;
    fs::create_dir_all(parent).context("create Scope CLI session directory")?;
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .context("open Scope CLI session rotation lock")?;
    file.lock()
        .context("wait for Scope CLI session rotation lock")?;
    Ok(file)
}

pub(crate) fn scope_config_dir() -> Option<PathBuf> {
    non_empty_path(env::var_os("XDG_CONFIG_HOME"))
        .or_else(|| non_empty_path(env::var_os("HOME")).map(|path| path.join(".config")))
        .or_else(|| non_empty_path(env::var_os("USERPROFILE")).map(|path| path.join(".config")))
        .map(|path| path.join("scope"))
}

fn non_empty_path(value: Option<OsString>) -> Option<PathBuf> {
    value.filter(|path| !path.is_empty()).map(PathBuf::from)
}

fn sessions_dir() -> anyhow::Result<PathBuf> {
    Ok(scope_config_dir()
        .context("locate Scope CLI session directory; set XDG_CONFIG_HOME or HOME")?
        .join("sessions"))
}

#[cfg(not(any(target_os = "macos", windows)))]
fn read_token_entry(key: &str) -> anyhow::Result<Option<String>> {
    let path = session_file_path(key)?;
    match fs::read_to_string(&path) {
        Ok(token) if token.trim().is_empty() => Ok(None),
        Ok(token) => Ok(Some(token.trim().to_string())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| {
            session_file_error_context("read Scope CLI session from local session file")
        }),
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn write_token_entry(key: &str, session_token: &str) -> anyhow::Result<()> {
    let path = session_file_path(key)?;
    let parent = path
        .parent()
        .context("Scope CLI session file path has no parent directory")?;
    fs::create_dir_all(parent)
        .with_context(|| session_file_error_context("create Scope CLI session directory"))?;
    restrict_directory_to_owner(parent)
        .with_context(|| session_file_error_context("secure Scope CLI session directory"))?;

    let temp_path = path.with_file_name(format!(
        ".{}.tmp.{}",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("scope-session"),
        std::process::id()
    ));
    write_session_file(&temp_path, session_token)
        .with_context(|| session_file_error_context("write Scope CLI session file"))?;
    fs::rename(&temp_path, &path)
        .with_context(|| session_file_error_context("replace Scope CLI session file"))?;
    restrict_file_to_owner(&path)
        .with_context(|| session_file_error_context("secure Scope CLI session file"))?;
    Ok(())
}

#[cfg(not(any(target_os = "macos", windows)))]
fn delete_token_entry(key: &str) -> anyhow::Result<()> {
    let path = session_file_path(key)?;
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => {
            Err(error).with_context(|| session_file_error_context("delete Scope CLI session file"))
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
fn read_token_entry(key: &str) -> anyhow::Result<Option<String>> {
    let entry = session_keychain_entry(key)?;
    match entry.get_password() {
        Ok(token) if token.trim().is_empty() => Ok(None),
        Ok(token) => Ok(Some(token)),
        Err(KeyringError::NoEntry) => Ok(None),
        Err(error) => Err(error).context(keychain_error_context(
            "read Scope CLI session from OS keychain",
        )),
    }
}

#[cfg(any(target_os = "macos", windows))]
fn write_token_entry(key: &str, session_token: &str) -> anyhow::Result<()> {
    let entry = session_keychain_entry(key)?;
    entry
        .set_password(session_token)
        .context(keychain_error_context(
            "store Scope CLI session in OS keychain",
        ))
}

#[cfg(any(target_os = "macos", windows))]
fn delete_token_entry(key: &str) -> anyhow::Result<()> {
    let entry = session_keychain_entry(key)?;
    match entry.delete_credential() {
        Ok(()) | Err(KeyringError::NoEntry) => Ok(()),
        Err(error) => Err(error).context(keychain_error_context(
            "delete Scope CLI session from OS keychain",
        )),
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn session_file_path(key: &str) -> anyhow::Result<PathBuf> {
    Ok(sessions_dir()
        .context(session_file_error_context(
            "locate Scope CLI session directory",
        ))?
        .join(key))
}

#[cfg(not(any(target_os = "macos", windows)))]
fn write_session_file(path: &Path, session_token: &str) -> anyhow::Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(session_token.as_bytes())?;
    file.sync_all()?;
    Ok(())
}

#[cfg(not(any(target_os = "macos", windows)))]
fn restrict_directory_to_owner(path: &Path) -> io::Result<()> {
    let mut permissions = fs::metadata(path)?.permissions();
    permissions.set_mode(0o700);
    fs::set_permissions(path, permissions)
}

#[cfg(not(any(target_os = "macos", windows)))]
fn restrict_file_to_owner(path: &Path) -> io::Result<()> {
    let mut permissions = fs::metadata(path)?.permissions();
    permissions.set_mode(0o600);
    fs::set_permissions(path, permissions)
}

#[cfg(not(any(target_os = "macos", windows)))]
fn session_file_error_context(action: &str) -> String {
    format!(
        "{action}\n\nScope stores CLI sessions in a local file on Linux with owner-only permissions. Make sure XDG_CONFIG_HOME or HOME points to a writable directory."
    )
}

#[cfg(any(target_os = "macos", windows))]
fn session_keychain_entry(key: &str) -> anyhow::Result<Entry> {
    install_native_credential_store();
    Entry::new(KEYCHAIN_SERVICE, key).context(keychain_error_context(
        "open OS keychain entry for Scope CLI session",
    ))
}

#[cfg(any(target_os = "macos", windows))]
fn install_native_credential_store() {
    SET_CREDENTIAL_STORE.call_once(|| {
        #[cfg(target_os = "macos")]
        {
            if let Ok(store) = apple_native_keyring_store::keychain::Store::new() {
                keyring_core::set_default_store(store);
            }
        }
        #[cfg(windows)]
        {
            if let Ok(store) = windows_native_keyring_store::Store::new() {
                keyring_core::set_default_store(store);
            }
        }
    });
}

#[cfg(any(target_os = "macos", windows))]
fn keychain_error_context(action: &str) -> String {
    format!(
        "{action}\n\nScope stores CLI sessions in the OS keychain. Make sure the OS credential store is available and unlocked."
    )
}

pub fn session_storage_key(api_url: &str) -> String {
    format!("cli-session-{}", hex::encode(api_url.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{api::http_client_builder, test_support::TempDir};
    use std::{io::Write, net::TcpListener, sync::Mutex, thread};

    const STATUS_DUE: &str = r#"{"user":{"id":"usr","handle":"owner","email":"owner@example.test","email_verified":true},"token_rotation_due":true}"#;
    const STATUS_FRESH: &str = r#"{"user":{"id":"usr","handle":"owner","email":"owner@example.test","email_verified":true},"token_rotation_due":false}"#;

    type Answer = Box<dyn FnOnce() -> Option<(u16, &'static str)> + Send>;

    fn answer(status: u16, body: &'static str) -> Answer {
        Box::new(move || Some((status, body)))
    }

    fn serve(answers: Vec<Answer>) -> (String, thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            answers
                .into_iter()
                .map(|answer| {
                    let (mut stream, _) = listener.accept().unwrap();
                    let request = crate::test_support::read_http_request(&mut stream).unwrap();
                    if let Some((status, body)) = answer() {
                        write!(
                            stream,
                            "HTTP/1.1 {status} Status\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .unwrap();
                    }
                    request
                })
                .collect()
        });
        (format!("http://{address}"), server)
    }

    fn bearer_of(request: &str) -> &str {
        let start = request
            .to_ascii_lowercase()
            .find("authorization: bearer ")
            .unwrap()
            + "authorization: bearer ".len();
        request[start..].split("\r\n").next().unwrap()
    }

    fn proposed_in(request: &str) -> String {
        let body = request.split_once("\r\n\r\n").unwrap().1;
        serde_json::from_str::<serde_json::Value>(body).unwrap()["session_token"]
            .as_str()
            .unwrap()
            .to_string()
    }

    struct MemorySlots {
        current: Mutex<Option<String>>,
        pending: Mutex<Option<String>>,
        lock_dir: TempDir,
    }

    impl MemorySlots {
        fn holding(token: &str) -> Arc<Self> {
            Arc::new(Self {
                current: Mutex::new(Some(token.to_string())),
                pending: Mutex::new(None),
                lock_dir: TempDir::new("session-lock"),
            })
        }

        fn slot(&self, slot: TokenSlot) -> std::sync::MutexGuard<'_, Option<String>> {
            match slot {
                TokenSlot::Current => self.current.lock().unwrap(),
                TokenSlot::Pending => self.pending.lock().unwrap(),
            }
        }

        fn held(&self) -> (Option<String>, Option<String>) {
            (
                self.slot(TokenSlot::Current).clone(),
                self.slot(TokenSlot::Pending).clone(),
            )
        }
    }

    impl SessionTokenSlots for MemorySlots {
        fn read(&self, slot: TokenSlot) -> anyhow::Result<Option<String>> {
            Ok(self.slot(slot).clone())
        }

        fn write(&self, slot: TokenSlot, token: &str) -> anyhow::Result<()> {
            *self.slot(slot) = Some(token.to_string());
            Ok(())
        }

        fn delete(&self, slot: TokenSlot) -> anyhow::Result<()> {
            *self.slot(slot) = None;
            Ok(())
        }

        fn lock_rotation(&self) -> anyhow::Result<fs::File> {
            locked_file(&self.lock_dir.path().join("rotation.lock"))
        }
    }

    fn process(api_url: &str, slots: &Arc<MemorySlots>) -> StoredCliSession {
        StoredCliSession::with_slots(
            &http_client_builder().build().unwrap(),
            api_url,
            slots.clone(),
        )
    }

    #[test]
    fn a_token_due_for_rotation_is_exchanged_for_one_the_cli_proposed() {
        let (api_url, server) = serve(vec![answer(200, STATUS_DUE), answer(204, "")]);
        let slots = MemorySlots::holding("scope_cli_old");
        validated_session(process(&api_url, &slots))
            .unwrap()
            .unwrap();
        let requests = server.join().unwrap();
        assert!(requests[1].starts_with("POST /v1/cli/session/rotation "));
        assert_eq!(bearer_of(&requests[1]), "scope_cli_old");
        let proposed = proposed_in(&requests[1]);
        CliSessionSecret::parse(&proposed).unwrap();
        assert_eq!(slots.held(), (Some(proposed), None));
    }

    #[test]
    fn a_lost_rotation_race_continues_with_the_token_the_winner_stored() {
        let slots = MemorySlots::holding("scope_cli_old");
        let winner = slots.clone();
        let (api_url, server) = serve(vec![Box::new(move || {
            *winner.slot(TokenSlot::Current) = Some("scope_cli_winner".into());
            Some((200, STATUS_DUE))
        })]);
        let session = validated_session(process(&api_url, &slots))
            .unwrap()
            .unwrap();
        server.join().unwrap();
        assert_eq!(
            session.credentials.current_token().unwrap(),
            "scope_cli_winner"
        );
    }

    #[test]
    fn a_rotation_whose_response_was_lost_is_completed_on_the_next_run() {
        let slots = MemorySlots::holding("scope_cli_old");
        let (api_url, server) = serve(vec![answer(200, STATUS_DUE), Box::new(|| None)]);
        assert!(validated_session(process(&api_url, &slots)).is_err());
        let proposed = proposed_in(&server.join().unwrap()[1]);

        let (api_url, server) = serve(vec![answer(200, STATUS_FRESH), answer(200, STATUS_FRESH)]);
        let session = validated_session(process(&api_url, &slots))
            .unwrap()
            .unwrap();
        assert_eq!(session.credentials.current_token().unwrap(), proposed);
        assert_eq!(slots.held(), (Some(proposed.clone()), None));
        for request in server.join().unwrap() {
            assert_eq!(bearer_of(&request), proposed);
        }
    }

    #[test]
    fn a_long_lived_session_sends_the_token_stored_when_each_request_is_made() {
        let slots = MemorySlots::holding("scope_cli_first");
        let (api_url, server) = serve(vec![answer(200, STATUS_FRESH), answer(200, STATUS_FRESH)]);
        let session = process(&api_url, &slots);
        let api = session.api();
        cli_session_status(api).unwrap().unwrap();
        process(&api_url, &slots)
            .sign_in("scope_cli_rotated_elsewhere")
            .unwrap();
        cli_session_status(api).unwrap().unwrap();
        let requests = server.join().unwrap();
        assert_eq!(bearer_of(&requests[0]), "scope_cli_first");
        assert_eq!(bearer_of(&requests[1]), "scope_cli_rotated_elsewhere");
    }

    #[test]
    fn session_storage_key_is_scoped_to_api_url() {
        let remote = session_storage_key("https://api.example.test");
        assert!(remote.starts_with("cli-session-"));
        assert_ne!(remote, session_storage_key("http://localhost:8080"));
    }
}
