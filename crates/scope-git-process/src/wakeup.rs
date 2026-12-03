use std::{
    sync::{
        Arc, Condvar, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    task::Wake,
    thread,
    time::Instant,
};

#[derive(Default)]
pub(crate) struct Wakeup {
    pending: Mutex<bool>,
    condvar: Condvar,
}

impl Wakeup {
    pub(crate) fn new() -> Arc<Self> {
        Arc::default()
    }

    pub(crate) fn notify(&self) {
        *self.pending.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.condvar.notify_all();
    }

    pub(crate) fn wait_until(&self, deadline: Instant) {
        let pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        let timeout = deadline.saturating_duration_since(Instant::now());
        let (mut pending, _) = self
            .condvar
            .wait_timeout_while(pending, timeout, |pending| !*pending)
            .unwrap_or_else(PoisonError::into_inner);
        *pending = false;
    }

    pub(crate) fn spawn<T, F>(self: &Arc<Self>, work: F) -> Worker<T>
    where
        T: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
    {
        let finished = Arc::new(AtomicBool::new(false));
        let completion = Completion {
            wakeup: Arc::clone(self),
            finished: Arc::clone(&finished),
        };
        let handle = thread::spawn(move || {
            let _completion = completion;
            work()
        });
        Worker { handle, finished }
    }
}

impl Wake for Wakeup {
    fn wake(self: Arc<Self>) {
        self.notify();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.notify();
    }
}

pub(crate) struct Worker<T> {
    handle: thread::JoinHandle<T>,
    finished: Arc<AtomicBool>,
}

impl<T> Worker<T> {
    pub(crate) fn is_finished(&self) -> bool {
        self.finished.load(Ordering::Acquire)
    }

    pub(crate) fn join(self) -> thread::Result<T> {
        self.handle.join()
    }
}

struct Completion {
    wakeup: Arc<Wakeup>,
    finished: Arc<AtomicBool>,
}

impl Drop for Completion {
    fn drop(&mut self) {
        self.finished.store(true, Ordering::Release);
        self.wakeup.notify();
    }
}
