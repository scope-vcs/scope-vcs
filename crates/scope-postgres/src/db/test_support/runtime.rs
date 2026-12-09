use std::{
    any::Any,
    cell::Cell,
    future::Future,
    panic::{AssertUnwindSafe, PanicHookInfo},
    sync::OnceLock,
    task::Poll,
};

thread_local! {
    static PANIC_LOCATION: Cell<Option<String>> = const { Cell::new(None) };
}

pub(super) fn run_test_future<R: Send + 'static>(
    future: impl Future<Output = R> + Send + 'static,
) -> R {
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    test_runtime().spawn(async move {
        let mut future = Some(Box::pin(future));
        let outcome = std::future::poll_fn(|cx| {
            PANIC_LOCATION.set(None);
            let polled = std::panic::catch_unwind(AssertUnwindSafe(|| {
                let running = future
                    .as_mut()
                    .expect("a finished test database future is not polled again");
                let poll = running.as_mut().poll(cx);
                if poll.is_ready() {
                    future = None;
                }
                poll
            }));
            match polled {
                Ok(poll) => poll.map(Ok),
                Err(payload) => Poll::Ready(Err(panic_report(payload))),
            }
        })
        .await;
        sender.send(outcome).ok();
    });
    match receiver
        .recv()
        .expect("test database runtime should not stop")
    {
        Ok(output) => output,
        Err(report) => panic!("test database future panicked at {report}"),
    }
}

pub(super) fn test_runtime() -> &'static tokio::runtime::Handle {
    static HANDLE: OnceLock<tokio::runtime::Handle> = OnceLock::new();
    HANDLE.get_or_init(|| {
        record_panic_locations();
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Runtime::new()
                .expect("creating test database runtime should succeed");
            sender
                .send(runtime.handle().clone())
                .expect("test database runtime handle should be awaited");
            runtime.block_on(std::future::pending::<()>());
        });
        receiver.recv().expect("test database runtime should start")
    })
}

fn record_panic_locations() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info: &PanicHookInfo<'_>| {
        PANIC_LOCATION.set(info.location().map(ToString::to_string));
        previous(info);
    }));
}

fn panic_report(payload: Box<dyn Any + Send>) -> String {
    let location = PANIC_LOCATION
        .take()
        .unwrap_or_else(|| "an unknown location".to_owned());
    let message = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("non-string panic payload")
        .to_owned();
    std::mem::forget(payload);
    format!("{location}: {message}")
}
