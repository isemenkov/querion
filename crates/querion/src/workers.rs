use std::any::Any;
use std::fmt;
use std::future::Future;
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use log::error;
use smol::Executor;
use smol::channel::{self, Receiver, Sender};
use smol::future::FutureExt;

pub(crate) type WakeFn = Arc<dyn Fn() + Send + Sync>;

/// Runs jobs off the UI thread and hands their results back through
/// `take`, calling `wake` when results are waiting.
///
/// Executor threads only poll async jobs; blocking jobs get threads of
/// their own so they never stall the async ones.
pub(crate) struct Workers<T> {
    executor: Arc<Executor<'static>>,
    outbox: Arc<Outbox<T>>,
    results: Receiver<Timed<T>>,
    stop: Sender<()>,
    threads: Vec<JoinHandle<()>>,
    live: Arc<AtomicUsize>,
}

/// A result and, for one a job returned, the time from starting the job
/// to its delivery.
type Timed<T> = (T, Option<Duration>);

struct Outbox<T> {
    sender: Sender<Timed<T>>,
    wake: WakeFn,
    pending: AtomicBool,
}

impl<T> Outbox<T> {
    fn deliver(&self, value: T, took: Option<Duration>) {
        if self.sender.try_send((value, took)).is_ok() && !self.pending.swap(true, Ordering::AcqRel)
        {
            (self.wake)();
        }
    }
}

impl<T: Send + 'static> Workers<T> {
    /// # Errors
    ///
    /// When a thread cannot be started.
    pub(crate) fn new(threads: usize, wake: WakeFn) -> Result<Self, String> {
        let (sender, results) = channel::unbounded();
        let (stop, stopped) = channel::bounded::<()>(1);
        let mut workers = Self {
            executor: Arc::new(Executor::new()),
            outbox: Arc::new(Outbox {
                sender,
                wake,
                pending: AtomicBool::new(false),
            }),
            results,
            stop,
            threads: Vec::with_capacity(threads),
            live: Arc::new(AtomicUsize::new(0)),
        };
        for n in 0..threads {
            let executor = Arc::clone(&workers.executor);
            let stopped = stopped.clone();
            let live = Arc::clone(&workers.live);
            live.fetch_add(1, Ordering::AcqRel);
            let spawned = thread::Builder::new()
                .name(format!("querion-worker-{n}"))
                .spawn(move || {
                    smol::block_on(executor.run(stopped.recv())).ok();
                    live.fetch_sub(1, Ordering::AcqRel);
                });
            match spawned {
                Ok(handle) => workers.threads.push(handle),
                Err(e) => {
                    workers.live.fetch_sub(1, Ordering::AcqRel);
                    return Err(format!("cannot start a worker thread: {e}"));
                }
            }
        }
        Ok(workers)
    }

    /// Runs `job` on a thread of its own; a panic in it is logged and its
    /// message passed through `on_panic`.
    ///
    /// # Errors
    ///
    /// When the thread cannot be started; the job does not run then.
    pub(crate) fn blocking<F, P>(&self, job: F, on_panic: P) -> Result<(), String>
    where
        F: FnOnce() -> T + Send + 'static,
        P: FnOnce(String) -> T + Send + 'static,
    {
        self.spawner().blocking(job, on_panic)
    }

    /// As `Spawner::blocking_held`.
    ///
    /// # Errors
    ///
    /// When the thread cannot be started; the job does not run then.
    pub(crate) fn blocking_held<H, F, P>(&self, held: H, job: F, on_panic: P) -> Result<(), String>
    where
        H: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
        P: FnOnce(String) -> T + Send + 'static,
    {
        self.spawner().blocking_held(held, job, on_panic)
    }

    /// A handle other threads use to start blocking jobs and deliver
    /// results.
    pub(crate) fn spawner(&self) -> Spawner<T> {
        Spawner {
            outbox: Arc::clone(&self.outbox),
        }
    }

    /// Runs `future` on the executor threads; panics as in `blocking`.
    pub(crate) fn spawn<F, P>(&self, future: F, on_panic: P)
    where
        F: Future<Output = T> + Send + 'static,
        P: FnOnce(String) -> T + Send + 'static,
    {
        let outbox = Arc::clone(&self.outbox);
        let started = Instant::now();
        self.executor
            .spawn(async move {
                let value = match AssertUnwindSafe(future).catch_unwind().await {
                    Ok(value) => value,
                    Err(payload) => on_panic(panicked(payload.as_ref())),
                };
                outbox.deliver(value, Some(started.elapsed()));
            })
            .detach();
    }

    /// Every result that is ready. The wake flag is cleared first, so a
    /// result sent while this drains wakes the event loop again.
    pub(crate) fn take(&self) -> Vec<T> {
        self.take_timed()
            .into_iter()
            .map(|(value, _)| value)
            .collect()
    }

    /// As `take`, each result with the time its job took from start to
    /// delivery; `None` for one handed over by `Spawner::deliver`.
    pub(crate) fn take_timed(&self) -> Vec<Timed<T>> {
        self.outbox.pending.swap(false, Ordering::AcqRel);
        let mut done = Vec::new();
        while let Ok(value) = self.results.try_recv() {
            done.push(value);
        }
        done
    }
}

/// Starts blocking jobs and delivers results to the `Workers` it came
/// from, from any thread.
pub(crate) struct Spawner<T> {
    outbox: Arc<Outbox<T>>,
}

impl<T> Clone for Spawner<T> {
    fn clone(&self) -> Self {
        Self {
            outbox: Arc::clone(&self.outbox),
        }
    }
}

impl<T> fmt::Debug for Spawner<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Spawner").finish_non_exhaustive()
    }
}

impl<T: Send + 'static> Spawner<T> {
    /// As `Workers::blocking`.
    ///
    /// Not `smol::unblock`: idle threads of its pool wake every 500 ms
    /// and never exit below the pool's 500-thread limit.
    ///
    /// # Errors
    ///
    /// When the thread cannot be started; the job does not run then.
    pub(crate) fn blocking<F, P>(&self, job: F, on_panic: P) -> Result<(), String>
    where
        F: FnOnce() -> T + Send + 'static,
        P: FnOnce(String) -> T + Send + 'static,
    {
        self.blocking_held((), job, on_panic)
    }

    /// As `blocking`, dropping `held` once the result is delivered, or
    /// when the job does not start.
    ///
    /// # Errors
    ///
    /// When the thread cannot be started; the job does not run then.
    pub(crate) fn blocking_held<H, F, P>(&self, held: H, job: F, on_panic: P) -> Result<(), String>
    where
        H: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
        P: FnOnce(String) -> T + Send + 'static,
    {
        let outbox = Arc::clone(&self.outbox);
        let started = Instant::now();
        thread::Builder::new()
            .name("querion-job".to_owned())
            .spawn(move || {
                let value = panic::catch_unwind(AssertUnwindSafe(job))
                    .unwrap_or_else(|payload| on_panic(panicked(payload.as_ref())));
                outbox.deliver(value, Some(started.elapsed()));
                drop(held);
            })
            .map(drop)
            .map_err(|e| format!("cannot start a background job: {e}"))
    }

    pub(crate) fn deliver(&self, value: T) {
        self.outbox.deliver(value, None);
    }
}

/// Runs `job` on a `querion-job` thread of its own and delivers nothing; a
/// panic in it is logged.
///
/// # Errors
///
/// When the thread cannot be started; the job does not run then.
pub(crate) fn detached<F>(job: F) -> Result<(), String>
where
    F: FnOnce() + Send + 'static,
{
    thread::Builder::new()
        .name("querion-job".to_owned())
        .spawn(move || {
            if let Err(payload) = panic::catch_unwind(AssertUnwindSafe(job)) {
                panicked(payload.as_ref());
            }
        })
        .map(drop)
        .map_err(|e| format!("cannot start a background job: {e}"))
}

/// Frees values on a `querion-drop` thread of its own, for values whose
/// drop takes long, such as a big syntax tree; without the thread they
/// are freed where they are given.
#[derive(Debug)]
pub(crate) struct Dropper {
    sender: Option<mpsc::Sender<Box<dyn Send>>>,
}

impl Default for Dropper {
    fn default() -> Self {
        Self::new()
    }
}

impl Dropper {
    pub(crate) fn new() -> Self {
        let (sender, receiver) = mpsc::channel::<Box<dyn Send>>();
        let started = thread::Builder::new()
            .name("querion-drop".to_owned())
            .spawn(move || receiver.into_iter().for_each(drop));
        match started {
            Ok(_) => Self {
                sender: Some(sender),
            },
            Err(e) => {
                error!("cannot start the thread that frees big values: {e}");
                Self { sender: None }
            }
        }
    }

    pub(crate) fn drop_later(&self, value: impl Send + 'static) {
        if let Some(sender) = &self.sender {
            sender.send(Box::new(value)).ok();
        }
    }
}

fn panicked(payload: &(dyn Any + Send)) -> String {
    let message = payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".to_owned());
    error!("a background job panicked: {message}");
    message
}

impl<T> Drop for Workers<T> {
    fn drop(&mut self) {
        self.stop.close();
        for handle in self.threads.drain(..) {
            if handle.join().is_err() {
                error!("a worker thread panicked");
            }
        }
    }
}

impl<T> fmt::Debug for Workers<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Workers")
            .field("threads", &self.threads.len())
            .field("waiting", &self.results.len())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    const LIMIT: Duration = Duration::from_secs(10);

    struct Flag(Arc<AtomicBool>);

    impl Drop for Flag {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    #[test]
    fn the_dropper_frees_values_on_its_thread() {
        let dropped = Arc::new(AtomicBool::new(false));
        Dropper::new().drop_later(Flag(Arc::clone(&dropped)));
        let deadline = Instant::now() + LIMIT;
        while !dropped.load(Ordering::Acquire) {
            assert!(Instant::now() < deadline, "never dropped");
            thread::yield_now();
        }
        let none = Dropper { sender: None };
        let inline = Arc::new(AtomicBool::new(false));
        none.drop_later(Flag(Arc::clone(&inline)));
        assert!(inline.load(Ordering::Acquire));
    }

    fn counting() -> (Arc<AtomicUsize>, WakeFn) {
        let wakes = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&wakes);
        let wake: WakeFn = Arc::new(move || {
            counter.fetch_add(1, Ordering::AcqRel);
        });
        (wakes, wake)
    }

    fn workers<T: Send + 'static>() -> (Workers<T>, Arc<AtomicUsize>) {
        let (wakes, wake) = counting();
        let workers = Workers::new(2, wake).unwrap_or_else(|e| panic!("{e}"));
        (workers, wakes)
    }

    fn collect<T: Send + 'static>(workers: &Workers<T>, count: usize) -> Vec<T> {
        let deadline = Instant::now() + LIMIT;
        let mut done = Vec::new();
        while done.len() < count {
            assert!(
                Instant::now() < deadline,
                "only {} of {count} results",
                done.len()
            );
            done.extend(workers.take());
            thread::yield_now();
        }
        done
    }

    fn wait_for(wakes: &AtomicUsize, at_least: usize) {
        let deadline = Instant::now() + LIMIT;
        while wakes.load(Ordering::Acquire) < at_least {
            assert!(Instant::now() < deadline, "no wake");
            thread::yield_now();
        }
    }

    #[test]
    fn a_blocking_job_arrives_and_wakes_once() {
        let (workers, wakes) = workers::<u32>();
        workers
            .blocking(|| 7, |_| 0)
            .unwrap_or_else(|e| panic!("{e}"));
        wait_for(&wakes, 1);
        assert_eq!(workers.take(), vec![7]);
        assert_eq!(wakes.load(Ordering::Acquire), 1);
    }

    #[test]
    fn jobs_carry_their_time_and_deliveries_none() {
        let (workers, wakes) = workers::<u32>();
        let pause = Duration::from_millis(20);
        workers
            .blocking(
                move || {
                    thread::sleep(pause);
                    1
                },
                |_| 0,
            )
            .unwrap_or_else(|e| panic!("{e}"));
        workers.spawn(async { 2 }, |_| 0);
        workers.spawner().deliver(3);
        wait_for(&wakes, 1);
        let deadline = Instant::now() + LIMIT;
        let mut done = Vec::new();
        while done.len() < 3 {
            assert!(Instant::now() < deadline, "only {} results", done.len());
            done.extend(workers.take_timed());
            thread::yield_now();
        }
        done.sort_by_key(|(value, _)| *value);
        assert!(done[0].1.is_some_and(|took| took >= pause), "{done:?}");
        assert!(done[1].1.is_some(), "{done:?}");
        assert_eq!(done[2], (3, None));
    }

    #[test]
    fn a_burst_of_jobs_arrives_whole_with_coalesced_wakes() {
        let (workers, wakes) = workers::<usize>();
        for n in 0..100 {
            workers
                .blocking(move || n, |_| usize::MAX)
                .unwrap_or_else(|e| panic!("{e}"));
        }
        let mut done = collect(&workers, 100);
        done.sort_unstable();
        assert_eq!(done, (0..100).collect::<Vec<_>>());
        let woken = wakes.load(Ordering::Acquire);
        assert!((1..=100).contains(&woken), "{woken} wakes");
    }

    #[test]
    fn a_result_after_take_wakes_again() {
        let (workers, wakes) = workers::<u32>();
        workers
            .blocking(|| 1, |_| 0)
            .unwrap_or_else(|e| panic!("{e}"));
        wait_for(&wakes, 1);
        assert_eq!(workers.take(), vec![1]);
        workers
            .blocking(|| 2, |_| 0)
            .unwrap_or_else(|e| panic!("{e}"));
        wait_for(&wakes, 2);
        assert_eq!(workers.take(), vec![2]);
    }

    #[test]
    fn a_pending_wake_is_not_repeated_until_taken() {
        let (workers, wakes) = workers::<u32>();
        workers
            .blocking(|| 1, |_| 0)
            .unwrap_or_else(|e| panic!("{e}"));
        wait_for(&wakes, 1);
        workers
            .blocking(|| 2, |_| 0)
            .unwrap_or_else(|e| panic!("{e}"));
        let deadline = Instant::now() + LIMIT;
        while workers.results.len() < 2 {
            assert!(Instant::now() < deadline, "second result missing");
            thread::yield_now();
        }
        assert_eq!(wakes.load(Ordering::Acquire), 1);
        let mut done = workers.take();
        done.sort_unstable();
        assert_eq!(done, vec![1, 2]);
    }

    #[test]
    fn a_panicking_job_reports_its_message_and_the_next_one_runs() {
        let (workers, _) = workers::<Result<u32, String>>();
        workers
            .blocking(|| panic!("boom"), Err)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(collect(&workers, 1), vec![Err("boom".to_owned())]);
        workers
            .blocking(|| Ok(3), Err)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(collect(&workers, 1), vec![Ok(3)]);
    }

    #[test]
    fn a_panicking_async_job_reports_its_message() {
        let (workers, _) = workers::<Result<u32, String>>();
        let message = String::from("async boom");
        workers.spawn(async move { panic!("{message}") }, Err);
        assert_eq!(collect(&workers, 1), vec![Err("async boom".to_owned())]);
    }

    #[test]
    fn an_async_job_arrives() {
        let (workers, wakes) = workers::<u32>();
        workers.spawn(
            async {
                smol::future::yield_now().await;
                5
            },
            |_| 0,
        );
        assert_eq!(collect(&workers, 1), vec![5]);
        assert!(wakes.load(Ordering::Acquire) >= 1);
    }

    #[test]
    fn a_spawner_on_another_thread_delivers() {
        let (workers, wakes) = workers::<Result<u32, String>>();
        let spawner = workers.spawner();
        let handle = thread::spawn(move || {
            spawner.deliver(Ok(1));
            spawner
                .blocking(|| Ok(2), Err)
                .unwrap_or_else(|e| panic!("{e}"));
            spawner
                .blocking(|| panic!("spawned boom"), Err)
                .unwrap_or_else(|e| panic!("{e}"));
            detached(|| panic!("detached boom")).unwrap_or_else(|e| panic!("{e}"));
            spawner.clone().blocking(|| Ok(3), Err)
        });
        assert_eq!(handle.join().ok(), Some(Ok(())));
        let mut done = collect(&workers, 4);
        done.sort();
        assert_eq!(
            done,
            vec![Ok(1), Ok(2), Ok(3), Err("spawned boom".to_owned())]
        );
        assert!(wakes.load(Ordering::Acquire) >= 1);
        assert!(format!("{:?}", workers.spawner()).starts_with("Spawner"));
    }

    #[test]
    fn dropping_joins_the_executor_threads() {
        let (workers, _) = workers::<u32>();
        let live = Arc::clone(&workers.live);
        assert_eq!(live.load(Ordering::Acquire), 2);
        workers.spawn(async { 1 }, |_| 0);
        drop(workers);
        assert_eq!(live.load(Ordering::Acquire), 0);
    }
}
