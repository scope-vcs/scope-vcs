use super::*;

pub(crate) fn assert_checked_out(actor: &Actor, checkout: &Value, request_head: &str) {
    assert_eq!(
        string_at(checkout, "/result/request/change/head_oid"),
        request_head
    );
    assert_eq!(
        string_at(checkout, "/result/head_oid"),
        git_stdout(&actor.repo, ["rev-parse", "HEAD"])
    );
}

pub(crate) fn remote_ref(actor: &Actor, refname: &str) -> String {
    let listed = git_stdout(&actor.repo, ["ls-remote", "origin", refname]);
    let oid = listed.split_whitespace().next();
    oid.unwrap_or_else(|| panic!("{refname} is not on origin"))
        .to_string()
}

pub(crate) fn tracked_request(actor: &Actor, view: &str, name: &str) -> String {
    let pattern = format!("refs/scope/requests/*/{view}/{name}");
    let tracked = git_stdout(
        &actor.repo,
        ["for-each-ref", "--format=%(objectname)", &pattern],
    );
    assert!(!tracked.is_empty(), "{pattern} was not fetched");
    tracked
}

pub(crate) fn assert_error<const N: usize>(actor: &Actor, args: [&str; N], code: &str) -> Value {
    let output = actor.run(std::iter::once("--json").chain(args));
    assert!(!output.status.success(), "command unexpectedly succeeded");
    let error = error_json(&output);
    assert_eq!(error["code"], code, "{error}");
    error
}

pub(crate) struct Actor {
    handle: &'static str,
    api_url: String,
    pub(crate) repository: String,
    config: PathBuf,
    pub(crate) repo: PathBuf,
}

impl Actor {
    pub(crate) fn new(
        handle: &'static str,
        workspace: &Path,
        api_url: &str,
        repository: &str,
    ) -> Self {
        let root = workspace.join(handle);
        let config = root.join("config");
        fs::create_dir_all(&config).unwrap();
        let response = scope_cli::api::http_client_builder()
            .build()
            .unwrap()
            .post(format!("{api_url}/v1/dev/cli-session/{handle}"))
            .send()
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .unwrap();
        let session_token = string_at(&response, "/session_token");
        write_session(&config, api_url, &session_token);
        Self {
            handle,
            api_url: api_url.to_string(),
            repository: repository.to_owned(),
            config,
            repo: root.join("repo"),
        }
    }

    pub(crate) fn clone_repo(&self, repository: &str) {
        let output = self
            .command(self.repo.parent().unwrap())
            .args(["--json", "clone", repository, self.repo.to_str().unwrap()])
            .output()
            .unwrap();
        assert_success(&output, &format!("{} clone", self.handle));
        let cloned: Value = serde_json::from_slice(&output.stdout)
            .expect("clone stdout must contain exactly one JSON result");
        assert_command(&cloned, "clone");
        assert_eq!(string_at(&cloned, "/result/repository"), repository);
        run_git(&self.repo, ["config", "--local", "user.name", self.handle]);
        run_git(
            &self.repo,
            [
                "config",
                "--local",
                "user.email",
                &format!("{}@example.test", self.handle),
            ],
        );
    }

    pub(crate) fn clone_to(&self, name: &str) -> PathBuf {
        let destination = self.repo.parent().unwrap().join(name);
        let output = self
            .command(self.repo.parent().unwrap())
            .args([
                "--json",
                "clone",
                &self.repository,
                destination.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert_success(&output, &format!("{} fresh clone", self.handle));
        destination
    }

    pub(crate) fn json<const N: usize>(&self, args: [&str; N]) -> Value {
        let action = args.join(" ");
        for attempt in 0..40 {
            let mut command_args = vec!["--json"];
            command_args.extend(args);
            let output = self.run(command_args);
            if output.status.success() {
                return serde_json::from_slice(&output.stdout)
                    .expect("successful command must emit JSON");
            }
            let retryable = output.status.code() == Some(6)
                && String::from_utf8_lossy(&output.stderr)
                    .lines()
                    .last()
                    .and_then(|line| serde_json::from_str::<Value>(line).ok())
                    .and_then(|error| error["retryable"].as_bool())
                    == Some(true);
            if retryable && attempt < 39 {
                thread::sleep(Duration::from_millis(100));
                continue;
            }
            assert_success(&output, &format!("{} scope {action}", self.handle));
        }
        unreachable!("bounded retry loop always returns or fails")
    }

    pub(crate) fn read(&self, path: &str) -> String {
        fs::read_to_string(self.repo.join(path)).unwrap()
    }

    pub(crate) fn sync_main(&self) {
        run_git(&self.repo, ["switch", "main"]);
        self.json(["pull"]);
    }

    pub(crate) fn publish(&self, path: &str, contents: &str, message: &str) -> String {
        fs::write(self.repo.join(path), contents).unwrap();
        run_git(&self.repo, ["add", path]);
        commit_all(&self.repo, message);
        let pushed = self.json(["request", "push"]);
        assert_command(&pushed, "request.push");
        string_at(&pushed, "/result/request/change/head_oid")
    }

    pub(crate) fn run<I, S>(&self, args: I) -> Output
    where
        I: IntoIterator<Item = S>,
        S: AsRef<std::ffi::OsStr>,
    {
        self.command(&self.repo).args(args).output().unwrap()
    }

    pub(crate) fn command(&self, cwd: &Path) -> Command {
        let binary = PathBuf::from(env!("CARGO_BIN_EXE_scope"));
        let binary_dir = binary.parent().unwrap();
        let path = env::join_paths(
            std::iter::once(binary_dir.to_path_buf())
                .chain(env::split_paths(&env::var_os("PATH").unwrap_or_default())),
        )
        .unwrap();
        let mut command = Command::new(binary);
        command
            .current_dir(cwd)
            .env("SCOPE_API_URL", &self.api_url)
            .env("XDG_CONFIG_HOME", &self.config)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.config.join("gitconfig"))
            .env("PATH", path);
        command
    }
}

pub(crate) fn write_session(config: &Path, api_url: &str, token: &str) {
    let sessions = config.join("scope/sessions");
    fs::create_dir_all(&sessions).unwrap();
    fs::write(
        sessions.join(scope_cli::auth::session_storage_key(api_url)),
        token,
    )
    .unwrap();
}

pub(crate) fn git_clone(remote: &str, destination: &Path) {
    let output = Command::new("git")
        .args(["clone", remote, destination.to_str().unwrap()])
        .output()
        .unwrap();
    assert_success(&output, "public Git clone");
}

pub(crate) fn error_json(output: &Output) -> Value {
    assert!(
        output.stdout.is_empty(),
        "failed finite commands must leave stdout empty"
    );
    serde_json::from_str(
        String::from_utf8_lossy(&output.stderr)
            .lines()
            .last()
            .expect("missing error envelope"),
    )
    .expect("final stderr line must contain an error envelope")
}

pub(crate) fn assert_command(document: &Value, expected: &str) {
    assert_eq!(
        document.pointer("/version").and_then(Value::as_u64),
        Some(1)
    );
    assert_eq!(string_at(document, "/command"), expected);
}

pub(crate) fn assert_request_absent(document: &Value, request_id: &str) {
    let requests = document["result"]["requests"].as_array().unwrap();
    assert!(
        requests
            .iter()
            .all(|row| row["request"]["id"] != request_id),
        "maintainer saw contributor draft {request_id}"
    );
}

pub(crate) fn assert_request_state(document: &Value, request_id: &str, state: &str) {
    let request = document["result"]["requests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["request"]["id"] == request_id)
        .unwrap_or_else(|| panic!("request {request_id} was not visible"));
    assert_eq!(request["request"]["state"], state);
}

pub(crate) fn string_at(document: &Value, pointer: &str) -> String {
    document
        .pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("missing string at {pointer}: {document}"))
        .to_string()
}

pub(crate) fn assert_layer(diff: &Value, path: &str) {
    assert_command(diff, "request.diff");
    let files = diff["result"]["files"].as_array().unwrap();
    assert_eq!(files.len(), 1, "layer review included other work: {diff}");
    assert_eq!(
        files[0]["diff"]["path"]
            .as_str()
            .unwrap()
            .trim_start_matches('/'),
        path
    );
    assert_eq!(files[0]["diff"]["new_content"]["text"], "child layer\n");
}
