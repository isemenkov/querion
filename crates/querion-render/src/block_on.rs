use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};

struct ThreadWaker(Thread);

impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.unpark();
    }
}

pub(crate) fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    let waker = Waker::from(Arc::new(ThreadWaker(thread::current())));
    let mut context = Context::from_waker(&waker);
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut context) {
            return output;
        }
        thread::park();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn ready_future_returns_its_value() {
        assert_eq!(block_on(async { 7 }), 7);
    }

    struct WakeFromThread {
        polled: bool,
        handle: Mutex<Option<thread::JoinHandle<()>>>,
    }

    impl Future for WakeFromThread {
        type Output = u8;

        fn poll(mut self: std::pin::Pin<&mut Self>, context: &mut Context<'_>) -> Poll<u8> {
            if self.polled {
                if let Some(handle) = self
                    .handle
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take()
                {
                    let _ = handle.join();
                }
                return Poll::Ready(3);
            }
            self.polled = true;
            let waker = context.waker().clone();
            *self
                .handle
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) =
                Some(thread::spawn(move || waker.wake()));
            Poll::Pending
        }
    }

    #[test]
    fn pending_future_resumes_after_wake() {
        let future = WakeFromThread {
            polled: false,
            handle: Mutex::new(None),
        };
        assert_eq!(block_on(future), 3);
    }
}
