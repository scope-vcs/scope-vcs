use std::{
    future::Future,
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::runtime::{Builder, Handle};

const CHECK_EVERY: Duration = Duration::from_millis(5);

pub fn block_on_listening_runtime<F: Future>(main: F) -> io::Result<F::Output> {
    let workers = Arc::new(Workers::default());
    let (parking, unparking) = (workers.clone(), workers.clone());
    let runtime = Builder::new_multi_thread()
        .enable_all()
        .on_thread_park(move || parking.park())
        .on_thread_unpark(move || unparking.unpark())
        .build()?;
    let (handle, watched) = (runtime.handle().clone(), workers.clone());
    let watcher = std::thread::Builder::new()
        .name("scope-listening".to_string())
        .spawn(move || watched.keep_one_listening(&handle))?;
    let output = runtime.block_on(main);
    workers.stopped.store(true, Ordering::Relaxed);
    watcher.join().ok();
    Ok(output)
}

#[derive(Default)]
struct Workers {
    parked: AtomicUsize,
    parks: AtomicUsize,
    stopped: AtomicBool,
}

impl Workers {
    fn park(&self) {
        self.parks.fetch_add(1, Ordering::Relaxed);
        self.parked.fetch_add(1, Ordering::Relaxed);
    }

    fn unpark(&self) {
        self.parked.fetch_sub(1, Ordering::Relaxed);
    }

    fn keep_one_listening(&self, runtime: &Handle) {
        let workers = runtime.metrics().num_workers();
        let mut seen = 0;
        while !self.stopped.load(Ordering::Relaxed) {
            std::thread::sleep(CHECK_EVERY);
            let parks = self.parks.load(Ordering::Relaxed);
            let some_worker_is_busy = self.parked.load(Ordering::Relaxed) < workers;
            let no_worker_went_back_to_listening = parks == seen;
            if some_worker_is_busy && no_worker_went_back_to_listening {
                let wake_an_idle_worker = async {};
                drop(runtime.spawn(wake_an_idle_worker));
            }
            seen = parks;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::Write as _,
        net::{TcpListener, TcpStream},
        sync::mpsc::{Receiver, channel},
    };
    use tokio::io::AsyncReadExt as _;

    fn connection() -> (TcpStream, tokio::net::TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        server.set_nonblocking(true).unwrap();
        (client, tokio::net::TcpStream::from_std(server).unwrap())
    }

    fn arrives(message: &Receiver<()>) -> bool {
        (0..2_000).any(|_| message.recv_timeout(Duration::from_millis(5)).is_ok())
    }

    #[test]
    fn a_request_is_read_while_another_one_computes() {
        block_on_listening_runtime(async {
            for _ in 0..20 {
                let (mut slow_client, mut slow) = connection();
                let (mut quick_client, mut quick) = connection();
                let (computing, is_computing) = channel();
                let (finish, may_finish) = channel::<()>();
                let (answered, is_answered) = channel();
                let slow = tokio::spawn(async move {
                    slow.read_u8().await.unwrap();
                    computing.send(()).unwrap();
                    may_finish.recv().ok();
                });
                let quick = tokio::spawn(async move {
                    quick.read_u8().await.unwrap();
                    answered.send(()).unwrap();
                });
                tokio::time::sleep(Duration::from_millis(5)).await;

                slow_client.write_all(b"s").unwrap();
                assert!(arrives(&is_computing));
                quick_client.write_all(b"q").unwrap();
                let read = arrives(&is_answered);
                drop(finish);
                assert!(read, "no worker listened while one was computing");
                slow.await.unwrap();
                quick.await.unwrap();
            }
        })
        .unwrap();
    }
}
