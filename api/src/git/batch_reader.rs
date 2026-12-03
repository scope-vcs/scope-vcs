use crate::{
    error::ApiError, git::command::prepare_git_subprocess, runtime_budgets::RuntimeBudgets,
};
use scope_git_process::{configure_process_group, kill_process_group};
use std::{
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc, Mutex, PoisonError, Weak,
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};

const MAX_IDLE_READERS: usize = 8;
const IDLE_READER_TTL: Duration = Duration::from_secs(30);
const OUTPUT_CHUNK_BYTES: usize = 64 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum BlobRead {
    Content(Vec<u8>),
    TooLarge { size_bytes: u64 },
}

pub(crate) struct GitBlobReaders {
    pool: Mutex<Pool>,
    this: Weak<Self>,
}

#[derive(Default)]
struct Pool {
    idle: Vec<IdleReader>,
    evictions: u64,
    sweeping: bool,
    closed: bool,
}

struct IdleReader {
    repo: PathBuf,
    reader: BatchReader,
    since: Instant,
}

impl GitBlobReaders {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new_cyclic(|this| Self {
            pool: Mutex::default(),
            this: this.clone(),
        })
    }

    pub(crate) fn read_blob(
        &self,
        repo: &Path,
        oid: &str,
        max_bytes: u64,
    ) -> Result<BlobRead, ApiError> {
        if !is_object_id(oid) {
            return Err(ApiError::bad_request(format!(
                "invalid Git object id {oid}"
            )));
        }
        let deadline = Instant::now() + RuntimeBudgets::default_git_command_timeout();
        let repo = repo.canonicalize().map_err(|error| {
            ApiError::infrastructure_unavailable(format!("opening Git repository: {error}"))
        })?;
        let read_failed = |error: io::Error| {
            ApiError::infrastructure_unavailable(format!("reading Git object {oid}: {error}"))
        };
        let (evictions, pooled) = self.checkout(&repo);
        if let Some(mut reader) = pooled {
            match reader.read_blob(oid, max_bytes, deadline) {
                Ok(Some(read)) => {
                    self.give_back(repo, evictions, reader);
                    return Ok(read);
                }
                Err(error) if error.kind() == io::ErrorKind::TimedOut => {
                    return Err(read_failed(error));
                }
                Ok(None) | Err(_) if Instant::now() >= deadline => {
                    return Err(read_failed(io::ErrorKind::TimedOut.into()));
                }
                Ok(None) | Err(_) => {}
            }
        }
        let mut reader = BatchReader::spawn(&repo)?;
        let read = reader
            .read_blob(oid, max_bytes, deadline)
            .map_err(read_failed)?;
        self.give_back(repo, evictions, reader);
        read.ok_or_else(|| {
            ApiError::infrastructure_unavailable(format!("Git object {oid} is missing"))
        })
    }

    pub(crate) fn evict_repository(&self, repo: &Path) {
        let evicted = {
            let mut pool = self.lock();
            pool.evictions += 1;
            let (evicted, idle): (Vec<_>, Vec<_>) = std::mem::take(&mut pool.idle)
                .into_iter()
                .partition(|idle| idle.repo == repo);
            pool.idle = idle;
            evicted
        };
        drop(evicted);
    }

    pub(crate) fn close(&self) {
        let idle = {
            let mut pool = self.lock();
            pool.closed = true;
            std::mem::take(&mut pool.idle)
        };
        drop(idle);
    }

    #[cfg(test)]
    pub(crate) fn idle_pids(&self) -> Vec<u32> {
        self.lock()
            .idle
            .iter()
            .map(|idle| idle.reader.child.id())
            .collect()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Pool> {
        self.pool.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn checkout(&self, repo: &Path) -> (u64, Option<BatchReader>) {
        let mut pool = self.lock();
        let reader = pool
            .idle
            .iter()
            .rposition(|idle| idle.repo == repo)
            .map(|index| pool.idle.remove(index).reader);
        (pool.evictions, reader)
    }

    fn give_back(&self, repo: PathBuf, evictions: u64, reader: BatchReader) {
        let mut pool = self.lock();
        if pool.closed || pool.evictions != evictions {
            drop(pool);
            drop(reader);
            return;
        }
        pool.idle.push(IdleReader {
            repo,
            reader,
            since: Instant::now(),
        });
        let evicted = pool.idle.len().saturating_sub(MAX_IDLE_READERS);
        let evicted = pool.idle.drain(..evicted).collect::<Vec<_>>();
        if !pool.sweeping {
            pool.sweeping = true;
            let this = self.this.clone();
            thread::spawn(move || sweep_idle_readers(&this));
        }
        drop(pool);
        drop(evicted);
    }

    fn evict_idle(&self) -> bool {
        let mut pool = self.lock();
        let (expired, idle): (Vec<_>, Vec<_>) = std::mem::take(&mut pool.idle)
            .into_iter()
            .partition(|idle| idle.since.elapsed() >= IDLE_READER_TTL);
        pool.idle = idle;
        pool.sweeping = !pool.idle.is_empty();
        let sweeping = pool.sweeping;
        drop(pool);
        drop(expired);
        sweeping
    }
}

impl Drop for GitBlobReaders {
    fn drop(&mut self) {
        self.close();
    }
}

fn sweep_idle_readers(readers: &Weak<GitBlobReaders>) {
    loop {
        thread::sleep(IDLE_READER_TTL);
        if !readers
            .upgrade()
            .is_some_and(|readers| readers.evict_idle())
        {
            return;
        }
    }
}

fn is_object_id(oid: &str) -> bool {
    matches!(oid.len(), 40 | 64) && oid.bytes().all(|byte| byte.is_ascii_hexdigit())
}

struct BatchReader {
    child: Child,
    stdin: ChildStdin,
    output: mpsc::Receiver<Vec<u8>>,
    buffered: Vec<u8>,
}

impl BatchReader {
    fn spawn(repo: &Path) -> Result<Self, ApiError> {
        let mut command = Command::new("git");
        command
            .arg("-C")
            .arg(repo)
            .args(["cat-file", "--batch-command"])
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        prepare_git_subprocess(&mut command)?;
        configure_process_group(&mut command);
        let mut child = command.spawn().map_err(|error| {
            ApiError::infrastructure_unavailable(format!("starting git cat-file: {error}"))
        })?;
        let (Some(stdin), Some(mut stdout)) = (child.stdin.take(), child.stdout.take()) else {
            terminate(&mut child);
            return Err(ApiError::internal_message(
                "git cat-file pipes are unavailable",
            ));
        };
        let (sender, output) = mpsc::channel();
        thread::spawn(move || {
            let mut chunk = vec![0; OUTPUT_CHUNK_BYTES];
            while let Ok(read @ 1..) = stdout.read(&mut chunk) {
                if sender.send(chunk[..read].to_vec()).is_err() {
                    return;
                }
            }
        });
        Ok(Self {
            child,
            stdin,
            output,
            buffered: Vec::new(),
        })
    }

    fn read_blob(
        &mut self,
        oid: &str,
        max_bytes: u64,
        deadline: Instant,
    ) -> io::Result<Option<BlobRead>> {
        self.stdin.write_all(format!("info {oid}\n").as_bytes())?;
        let Some(size_bytes) = self.blob_header(oid, deadline)? else {
            return Ok(None);
        };
        if size_bytes > max_bytes {
            return Ok(Some(BlobRead::TooLarge { size_bytes }));
        }
        self.stdin
            .write_all(format!("contents {oid}\n").as_bytes())?;
        if self.blob_header(oid, deadline)? != Some(size_bytes) {
            return Err(io::Error::other("Git object changed between reads"));
        }
        let terminated_size = usize::try_from(size_bytes)
            .ok()
            .and_then(|size| size.checked_add(1))
            .ok_or_else(|| io::Error::other("Git object exceeds addressable memory"))?;
        let mut content = self.read_exact(terminated_size, deadline)?;
        if content.pop() != Some(b'\n') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "git cat-file content is not newline terminated",
            ));
        }
        Ok(Some(BlobRead::Content(content)))
    }

    fn blob_header(&mut self, oid: &str, deadline: Instant) -> io::Result<Option<u64>> {
        let line = self.read_line(deadline)?;
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "unexpected git cat-file response: {}",
                    String::from_utf8_lossy(&line)
                ),
            )
        };
        let mut fields = line.split(|byte| *byte == b' ');
        if fields.next() != Some(oid.as_bytes()) {
            return Err(invalid());
        }
        match (fields.next(), fields.next(), fields.next()) {
            (Some(b"missing"), None, None) => Ok(None),
            (Some(b"blob"), Some(size), None) => std::str::from_utf8(size)
                .ok()
                .and_then(|size| size.parse().ok())
                .map(Some)
                .ok_or_else(invalid),
            _ => Err(invalid()),
        }
    }

    fn read_line(&mut self, deadline: Instant) -> io::Result<Vec<u8>> {
        let mut searched = 0;
        loop {
            if let Some(end) = self.buffered[searched..]
                .iter()
                .position(|byte| *byte == b'\n')
            {
                let mut line = self.read_exact(searched + end + 1, deadline)?;
                line.pop();
                return Ok(line);
            }
            searched = self.buffered.len();
            self.fill(deadline)?;
        }
    }

    fn read_exact(&mut self, len: usize, deadline: Instant) -> io::Result<Vec<u8>> {
        while self.buffered.len() < len {
            self.fill(deadline)?;
        }
        let rest = self.buffered.split_off(len);
        Ok(std::mem::replace(&mut self.buffered, rest))
    }

    fn fill(&mut self, deadline: Instant) -> io::Result<()> {
        let timeout = deadline.saturating_duration_since(Instant::now());
        match self.output.recv_timeout(timeout) {
            Ok(chunk) => {
                self.buffered.extend_from_slice(&chunk);
                Ok(())
            }
            Err(RecvTimeoutError::Timeout) => Err(io::ErrorKind::TimedOut.into()),
            Err(RecvTimeoutError::Disconnected) => Err(io::ErrorKind::UnexpectedEof.into()),
        }
    }
}

impl Drop for BatchReader {
    fn drop(&mut self) {
        terminate(&mut self.child);
    }
}

fn terminate(child: &mut Child) {
    kill_process_group(child.id());
    child.kill().ok();
    child.wait().ok();
}

#[cfg(test)]
mod tests;
