use crate::{
    error::ApiError,
    git::{GitTransferClock, GitTransferLimits},
    http::request_limits::ClientAddress,
};
use axum::{body::Bytes, http::HeaderMap};
use scope_api_contract::CAPACITY_EXHAUSTED_MESSAGE;
use std::{
    collections::{HashMap, VecDeque},
    fs::File,
    io,
    os::unix::fs::FileExt as _,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
    time::Duration,
};
use tokio::{
    runtime::Handle,
    sync::{Notify, OwnedSemaphorePermit, Semaphore, mpsc},
};
use tokio_stream::wrappers::ReceiverStream;
use tracing::Instrument as _;

const BLOCK_BYTES: usize = 64 * 1024;
const BLOCKS_PER_SLOT: usize = 512;
const MEMORY_BYTES: usize = 2 * BLOCK_BYTES;
const CHUNKS_IN_FLIGHT: usize = 2;
const SPACE_LEFT_TO_OTHERS: u64 = 1024 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum DownloadClient {
    User(String),
    Address(Option<ClientAddress>),
}

impl DownloadClient {
    pub(crate) fn of(user_id: Option<&str>, headers: &HeaderMap) -> Self {
        match user_id {
            Some(user_id) => Self::User(user_id.to_string()),
            None => Self::Address(ClientAddress::of(headers, None)),
        }
    }
}

pub(crate) struct DownloadSlots {
    pub(crate) started: usize,
    pub(crate) being_written: usize,
}

pub(crate) struct Downloads {
    started: Shares,
    extra_room: Shares,
    being_written: Shares,
    wait: Duration,
    limits: GitTransferLimits,
}

impl Downloads {
    pub(crate) fn new(slots: DownloadSlots, wait: Duration, limits: GitTransferLimits) -> Self {
        Self {
            started: Shares::new(slots.started),
            extra_room: Shares::new(slots.started),
            being_written: Shares::new(slots.being_written),
            wait,
            limits,
        }
    }

    pub(crate) async fn admit(&self, client: DownloadClient) -> Result<Download, ApiError> {
        let held = self.started.of(&client).take(self.wait).await?;
        let until_stalled_ones_end = self.limits.idle;
        let being_written = self
            .being_written
            .of(&client)
            .take(until_stalled_ones_end)
            .await?;
        Ok(Download {
            held,
            being_written,
            extra_room: self.extra_room.of(&client),
            retry: self.wait,
            limits: self.limits,
        })
    }

    #[cfg(test)]
    pub(crate) fn free_slots(&self) -> usize {
        self.started.free() + self.extra_room.free()
    }
}

struct Shares {
    for_anyone: Arc<Semaphore>,
    one_per_client: Arc<Semaphore>,
    clients: Mutex<HashMap<DownloadClient, Weak<Semaphore>>>,
}

impl Shares {
    fn new(slots: usize) -> Self {
        Self {
            for_anyone: Arc::new(Semaphore::new(slots.div_ceil(2))),
            one_per_client: Arc::new(Semaphore::new(slots / 2)),
            clients: Mutex::default(),
        }
    }

    fn of(&self, client: &DownloadClient) -> Share {
        let mut clients = self.clients.lock().unwrap_or_else(PoisonError::into_inner);
        let existing = clients.get(client).and_then(Weak::upgrade);
        let own = existing.unwrap_or_else(|| {
            clients.retain(|_, own| own.strong_count() > 0);
            let own = Arc::new(Semaphore::new(1));
            clients.insert(client.clone(), Arc::downgrade(&own));
            own
        });
        Share {
            own,
            for_anyone: self.for_anyone.clone(),
            one_per_client: self.one_per_client.clone(),
        }
    }

    #[cfg(test)]
    fn free(&self) -> usize {
        self.for_anyone.available_permits() + self.one_per_client.available_permits()
    }
}

struct Share {
    own: Arc<Semaphore>,
    for_anyone: Arc<Semaphore>,
    one_per_client: Arc<Semaphore>,
}

impl Share {
    async fn take(&self, wait: Duration) -> Result<HeldSlot, ApiError> {
        let shared = self.for_anyone.clone().acquire_owned();
        let reserved = async {
            let own = self.own.clone().acquire_owned().await;
            (own, self.one_per_client.clone().acquire_owned().await)
        };
        let slot = async {
            tokio::select! {
                biased;
                slot = shared => Some(HeldSlot { _slot: slot.ok()?, _own: None }),
                (own, slot) = reserved => Some(HeldSlot { _slot: slot.ok()?, _own: own.ok() }),
            }
        };
        let slot = tokio::time::timeout(wait, slot).await.ok().flatten();
        slot.ok_or_else(|| {
            tracing::warn!("download capacity admission timed out");
            ApiError::too_many_requests(CAPACITY_EXHAUSTED_MESSAGE)
        })
    }

    fn take_if_free(&self) -> Option<HeldSlot> {
        if let Ok(slot) = self.for_anyone.clone().try_acquire_owned() {
            return Some(HeldSlot {
                _slot: slot,
                _own: None,
            });
        }
        let own = self.own.clone().try_acquire_owned().ok()?;
        Some(HeldSlot {
            _slot: self.one_per_client.clone().try_acquire_owned().ok()?,
            _own: Some(own),
        })
    }
}

struct HeldSlot {
    _slot: OwnedSemaphorePermit,
    _own: Option<OwnedSemaphorePermit>,
}

pub(crate) struct Download {
    held: HeldSlot,
    being_written: HeldSlot,
    extra_room: Share,
    retry: Duration,
    limits: GitTransferLimits,
}

impl Download {
    pub(crate) fn limits(&self) -> GitTransferLimits {
        self.limits
    }

    pub(crate) fn open(self, folder: &Path) -> (DownloadWriter, ReceiverStream<io::Result<Bytes>>) {
        let unsent = Arc::new(Unsent {
            pending: Mutex::new(Pending {
                memory: VecDeque::new(),
                memory_bytes: 0,
                disk: Disk {
                    folder: folder.to_path_buf(),
                    file: None,
                    stored: VecDeque::new(),
                    free: Vec::new(),
                    blocks: 0,
                    held: vec![self.held],
                    extra_room: self.extra_room,
                    failed: false,
                },
                finished: None,
                client_left: false,
            }),
            added: Notify::new(),
            taken: Notify::new(),
        });
        let (sender, receiver) = mpsc::channel(CHUNKS_IN_FLIGHT + 1);
        let sending = send(unsent.clone(), sender, self.limits.start());
        tokio::spawn(sending.in_current_span());
        let writer = DownloadWriter {
            unsent,
            _being_written: self.being_written,
            retry: self.retry,
            runtime: Handle::current(),
        };
        (writer, ReceiverStream::new(receiver))
    }
}

struct Pending {
    memory: VecDeque<Bytes>,
    memory_bytes: usize,
    disk: Disk,
    finished: Option<io::Result<()>>,
    client_left: bool,
}

struct Disk {
    folder: PathBuf,
    file: Option<Arc<File>>,
    stored: VecDeque<StoredBlock>,
    free: Vec<usize>,
    blocks: usize,
    held: Vec<HeldSlot>,
    extra_room: Share,
    failed: bool,
}

struct StoredBlock {
    block: usize,
    sent: usize,
    filled: usize,
}

#[derive(Clone, Copy)]
struct Place {
    block: usize,
    filled: usize,
}

impl Place {
    fn offset(self) -> u64 {
        (self.block * BLOCK_BYTES + self.filled) as u64
    }
}

enum Next {
    Chunk(Bytes),
    Stored(Arc<File>, Place, usize),
    Finished(io::Result<()>),
    Wait,
}

impl Pending {
    fn next(&mut self) -> Next {
        if let Some(chunk) = self.memory.pop_front() {
            self.memory_bytes -= chunk.len();
            return Next::Chunk(chunk);
        }
        self.disk.reuse_sent_blocks();
        if let Some((file, place, length)) = self.disk.unsent() {
            return Next::Stored(file, place, length);
        }
        self.finished.take().map_or(Next::Wait, Next::Finished)
    }

    fn keep_in_memory(&mut self, bytes: &[u8]) -> bool {
        let fits = self.disk.unsent().is_none() && self.memory_bytes + bytes.len() <= MEMORY_BYTES;
        if fits {
            self.memory_bytes += bytes.len();
            self.memory.push_back(Bytes::copy_from_slice(bytes));
        }
        fits
    }
}

impl Disk {
    fn unsent(&self) -> Option<(Arc<File>, Place, usize)> {
        let next = self.stored.iter().find(|next| next.sent < next.filled)?;
        let place = Place {
            block: next.block,
            filled: next.sent,
        };
        Some((self.file.clone()?, place, next.filled - next.sent))
    }

    fn reuse_sent_blocks(&mut self) {
        while let Some(first) = self.stored.front()
            && first.sent == first.filled
            && (self.stored.len() > 1 || first.filled == BLOCK_BYTES)
        {
            self.free.push(first.block);
            self.stored.pop_front();
        }
    }

    fn place(&mut self) -> Option<Place> {
        if let Some(last) = self.stored.back()
            && last.filled < BLOCK_BYTES
            && !self.failed
        {
            return Some(Place {
                block: last.block,
                filled: last.filled,
            });
        }
        let block = self.free.pop().or_else(|| self.new_block())?;
        Some(Place { block, filled: 0 })
    }

    fn new_block(&mut self) -> Option<usize> {
        if self.failed || !self.leaves_space_to_others() {
            return None;
        }
        if self.blocks == self.held.len() * BLOCKS_PER_SLOT {
            self.held.push(self.extra_room.take_if_free()?);
        }
        self.blocks += 1;
        Some(self.blocks - 1)
    }

    fn leaves_space_to_others(&self) -> bool {
        !self.blocks.is_multiple_of(BLOCKS_PER_SLOT)
            || rustix::fs::statvfs(&self.folder)
                .is_ok_and(|disk| disk.f_bavail * disk.f_frsize >= SPACE_LEFT_TO_OTHERS)
    }

    fn file(&mut self) -> io::Result<Arc<File>> {
        if let Some(file) = &self.file {
            return Ok(file.clone());
        }
        let file = Arc::new(tempfile::tempfile_in(&self.folder)?);
        self.file = Some(file.clone());
        Ok(file)
    }

    fn stored(&mut self, place: Place, length: usize) {
        let filled = place.filled + length;
        match self.stored.back_mut() {
            Some(last) if place.filled > 0 => last.filled = filled,
            _ => self.stored.push_back(StoredBlock {
                block: place.block,
                sent: 0,
                filled,
            }),
        }
    }
}

struct Unsent {
    pending: Mutex<Pending>,
    added: Notify,
    taken: Notify,
}

impl Unsent {
    fn pending(&self) -> MutexGuard<'_, Pending> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn next(&self) -> Option<io::Result<Bytes>> {
        loop {
            let next = self.pending().next();
            self.taken.notify_one();
            return match next {
                Next::Chunk(chunk) => Some(Ok(chunk)),
                Next::Stored(file, place, length) => Some(self.read(file, place, length).await),
                Next::Finished(result) => result.err().map(Err),
                Next::Wait => {
                    self.added.notified().await;
                    continue;
                }
            };
        }
    }

    async fn read(&self, file: Arc<File>, place: Place, length: usize) -> io::Result<Bytes> {
        let chunk = tokio::task::spawn_blocking(move || {
            let mut chunk = vec![0; length];
            file.read_exact_at(&mut chunk, place.offset())
                .map(|()| chunk)
        })
        .await
        .map_err(io::Error::other)??;
        let mut pending = self.pending();
        let mut unsent = pending.disk.stored.iter_mut();
        if let Some(sent) = unsent.find(|stored| stored.sent < stored.filled) {
            sent.sent += length;
        }
        drop(pending);
        Ok(Bytes::from(chunk))
    }

    fn client_left(&self) {
        self.pending().client_left = true;
        self.taken.notify_one();
    }
}

async fn send(
    unsent: Arc<Unsent>,
    sender: mpsc::Sender<io::Result<Bytes>>,
    clock: GitTransferClock,
) {
    let Ok(ending) = sender.clone().try_reserve_owned() else {
        return unsent.client_left();
    };
    let failure = loop {
        let next = tokio::select! {
            biased;
            () = sender.closed() => None,
            next = unsent.next() => next,
        };
        let chunk = match next {
            Some(Ok(chunk)) => chunk,
            Some(Err(error)) => break Some(error),
            None => break None,
        };
        match tokio::time::timeout_at(clock.idle_deadline(), sender.send(Ok(chunk))).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) => break None,
            Err(_) => {
                let stopped = "the download client stopped reading before the transfer limits";
                tracing::info!("{stopped}");
                break Some(io::Error::new(io::ErrorKind::TimedOut, stopped));
            }
        }
    };
    if let Some(error) = failure {
        ending.send(Err(error));
    }
    unsent.client_left();
}

pub(crate) struct DownloadWriter {
    unsent: Arc<Unsent>,
    _being_written: HeldSlot,
    retry: Duration,
    runtime: Handle,
}

impl DownloadWriter {
    pub(crate) fn write(&self, mut bytes: &[u8]) -> io::Result<()> {
        while !bytes.is_empty() {
            let next = &bytes[..bytes.len().min(BLOCK_BYTES)];
            bytes = &bytes[self.write_some(next)?..];
        }
        Ok(())
    }

    pub(crate) fn finish(self, result: io::Result<()>) {
        self.end(result);
    }

    fn end(&self, result: io::Result<()>) {
        self.unsent.pending().finished.get_or_insert(result);
        self.unsent.added.notify_one();
    }

    fn write_some(&self, bytes: &[u8]) -> io::Result<usize> {
        loop {
            let place = {
                let mut pending = self.unsent.pending();
                if pending.client_left {
                    return Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "the download client disconnected",
                    ));
                }
                if pending.keep_in_memory(bytes) {
                    drop(pending);
                    self.unsent.added.notify_one();
                    return Ok(bytes.len());
                }
                pending.disk.place()
            };
            let Some(place) = place else {
                self.wait_for_the_client();
                continue;
            };
            let part = &bytes[..bytes.len().min(BLOCK_BYTES - place.filled)];
            match self.store(part, place) {
                Ok(()) => return Ok(part.len()),
                Err(error) => {
                    if !std::mem::replace(&mut self.unsent.pending().disk.failed, true) {
                        tracing::warn!(%error, "an unread download could not be stored on disk");
                    }
                }
            }
        }
    }

    fn wait_for_the_client(&self) {
        let taken = self.unsent.taken.notified();
        drop(
            self.runtime
                .block_on(async { tokio::time::timeout(self.retry, taken).await }),
        );
    }

    fn store(&self, part: &[u8], place: Place) -> io::Result<()> {
        let file = self.unsent.pending().disk.file()?;
        file.write_all_at(part, place.offset())?;
        self.unsent.pending().disk.stored(place, part.len());
        self.unsent.added.notify_one();
        Ok(())
    }
}

impl Drop for DownloadWriter {
    fn drop(&mut self) {
        self.end(Err(io::Error::other("the download ended early")));
    }
}

#[cfg(test)]
mod tests;
