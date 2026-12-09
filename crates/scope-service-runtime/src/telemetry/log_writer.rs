use std::{
    io::{self, Write},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{Receiver, Sender, SyncSender, TrySendError, channel, sync_channel},
    },
    time::{Duration, Instant},
};
use tracing_subscriber::fmt::MakeWriter;

const QUEUED_LOG_LINES: usize = 16_384;

enum Queued {
    Line(Vec<u8>),
    Flush(Sender<()>),
}

pub(super) struct QueuedLogWriter {
    lines: SyncSender<Queued>,
    dropped: Arc<AtomicU64>,
}

pub(super) struct LogFlush {
    lines: SyncSender<Queued>,
}

impl LogFlush {
    pub(super) fn flush(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let (done, flushed) = channel();
        let mut request = Queued::Flush(done);
        loop {
            match self.lines.try_send(request) {
                Ok(()) => break,
                Err(TrySendError::Full(returned)) if Instant::now() < deadline => {
                    request = returned;
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(TrySendError::Disconnected(_) | TrySendError::Full(_)) => return false,
            }
        }
        flushed
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .is_ok()
    }
}

impl QueuedLogWriter {
    pub(super) fn stdout() -> io::Result<Self> {
        Self::start(io::stdout, QUEUED_LOG_LINES)
    }

    fn start<W>(output: impl FnOnce() -> W + Send + 'static, capacity: usize) -> io::Result<Self>
    where
        W: Write,
    {
        let (lines, queued) = sync_channel(capacity);
        let dropped = Arc::new(AtomicU64::new(0));
        let dropped_for_output = dropped.clone();
        std::thread::Builder::new()
            .name("scope-log-writer".to_string())
            .spawn(move || write_queued_lines(output(), queued, &dropped_for_output))?;
        Ok(Self { lines, dropped })
    }

    pub(super) fn flusher(&self) -> LogFlush {
        LogFlush {
            lines: self.lines.clone(),
        }
    }
}

fn write_queued_lines(output: impl Write, queued: Receiver<Queued>, dropped: &AtomicU64) {
    let mut output = io::BufWriter::new(output);
    let mut flushes = Vec::new();
    while let Ok(first) = queued.recv() {
        for message in std::iter::once(first).chain(queued.try_iter()) {
            match message {
                Queued::Line(line) => {
                    output.write_all(&line).ok();
                }
                Queued::Flush(done) => flushes.push(done),
            }
        }
        let skipped = dropped.swap(0, Ordering::Relaxed);
        if skipped > 0 {
            writeln!(
                output,
                "scope log writer dropped {skipped} lines while its output was saturated"
            )
            .ok();
        }
        output.flush().ok();
        for done in flushes.drain(..) {
            done.send(()).ok();
        }
    }
}

pub(super) struct QueuedLine<'a> {
    line: Vec<u8>,
    writer: &'a QueuedLogWriter,
}

impl Write for QueuedLine<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.line.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for QueuedLine<'_> {
    fn drop(&mut self) {
        if self.line.is_empty() {
            return;
        }
        match self
            .writer
            .lines
            .try_send(Queued::Line(std::mem::take(&mut self.line)))
        {
            Ok(()) | Err(TrySendError::Disconnected(_)) => {}
            Err(TrySendError::Full(_)) => {
                self.writer.dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

impl<'a> MakeWriter<'a> for QueuedLogWriter {
    type Writer = QueuedLine<'a>;

    fn make_writer(&'a self) -> Self::Writer {
        QueuedLine {
            line: Vec::new(),
            writer: self,
        }
    }
}
