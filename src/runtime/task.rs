//! A small, single-threaded cooperative executor for typed tasks.
//!
//! The scheduler polls one future at a time. Wakers enqueue a task at most
//! once, so a task that wakes itself during a poll is picked up on the next
//! scheduler turn. This is a runtime foundation; language-level task groups,
//! cancellation scopes, and channels are layered on separately.

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::task::{Context, Poll, Wake, Waker};

type BoxTaskFuture = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

/// A cooperative executor. Each call to [`run`](Self::run) drives one root
/// future and any tasks it awaits until the root completes or the queue stalls.
#[derive(Default)]
pub struct Executor {
    scheduler: Arc<Scheduler>,
}

impl Executor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Create a handle that can schedule tasks on this executor.
    pub fn spawner(&self) -> Spawner {
        Spawner {
            scheduler: Arc::clone(&self.scheduler),
        }
    }

    /// Run a root future and return its value.
    ///
    /// If every runnable task is waiting and no waker has queued another turn,
    /// this drops the executor's pending task futures and returns
    /// [`RunError::Stalled`] instead of busy-spinning.
    pub fn run<F, T>(&mut self, future: F) -> Result<T, RunError>
    where
        F: Future<Output = T> + Send + 'static,
        T: Send + 'static,
    {
        let root = self.spawner().spawn(future);
        loop {
            if let Some(output) = root.take_result() {
                return output.map_err(|_| RunError::Cancelled);
            }

            let next = lock(&self.scheduler.ready).pop_front();
            let Some(task) = next else {
                self.scheduler.cancel_pending();
                return Err(RunError::Stalled);
            };
            task.poll();
        }
    }
}

/// A thread-safe handle for creating tasks owned by an executor.
#[derive(Clone)]
pub struct Spawner {
    scheduler: Arc<Scheduler>,
}

impl Spawner {
    /// Schedule a future and return a typed handle for its result.
    pub fn spawn<F, T>(&self, future: F) -> JoinHandle<T>
    where
        F: Future<Output = T> + Send + 'static,
        T: Send + 'static,
    {
        let result = Arc::new(Mutex::new(JoinState {
            value: None,
            waker: None,
        }));
        let task_result = Arc::clone(&result);
        let abort_result = Arc::clone(&result);
        let wrapped = async move {
            let value = future.await;
            let wake = {
                let mut state = lock(&task_result);
                state.value = Some(Ok(value));
                state.waker.take()
            };
            if let Some(waker) = wake {
                waker.wake();
            }
        };

        let task = Arc::new(Task {
            future: Mutex::new(Some(Box::pin(wrapped))),
            on_abort: Mutex::new(Some(Box::new(move || {
                let wake = {
                    let mut state = lock(&abort_result);
                    state.value = Some(Err(TaskCancelled));
                    state.waker.take()
                };
                if let Some(waker) = wake {
                    waker.wake();
                }
            }))),
            scheduler: Arc::downgrade(&self.scheduler),
            queued: AtomicBool::new(false),
        });
        {
            let mut tasks = lock(&self.scheduler.tasks);
            tasks.retain(|task| task.strong_count() > 0);
            tasks.push(Arc::downgrade(&task));
        }
        task.schedule();

        JoinHandle { result }
    }
}

/// A future that resolves to the value returned by a spawned task.
pub struct JoinHandle<T> {
    result: Arc<Mutex<JoinState<T>>>,
}

impl<T: Send + 'static> Future for JoinHandle<T> {
    type Output = Result<T, TaskCancelled>;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        let mut state = lock(&self.get_mut().result);
        if let Some(value) = state.value.take() {
            Poll::Ready(value)
        } else {
            state.waker = Some(context.waker().clone());
            Poll::Pending
        }
    }
}

impl<T> JoinHandle<T> {
    fn take_result(&self) -> Option<Result<T, TaskCancelled>> {
        lock(&self.result).value.take()
    }
}

struct JoinState<T> {
    value: Option<Result<T, TaskCancelled>>,
    waker: Option<Waker>,
}

#[derive(Default)]
struct Scheduler {
    ready: Mutex<VecDeque<Arc<Task>>>,
    tasks: Mutex<Vec<Weak<Task>>>,
}

impl Scheduler {
    fn cancel_pending(&self) {
        let tasks = {
            let mut registered = lock(&self.tasks);
            let live = registered
                .iter()
                .filter_map(Weak::upgrade)
                .collect::<Vec<_>>();
            registered.clear();
            live
        };
        lock(&self.ready).clear();
        for task in tasks {
            lock(&task.future).take();
            if let Some(on_abort) = lock(&task.on_abort).take() {
                on_abort();
            }
        }
        lock(&self.ready).clear();
    }
}

struct Task {
    future: Mutex<Option<BoxTaskFuture>>,
    on_abort: Mutex<Option<Box<dyn FnOnce() + Send + 'static>>>,
    scheduler: Weak<Scheduler>,
    queued: AtomicBool,
}

impl Task {
    fn schedule(self: &Arc<Self>) {
        if self.queued.swap(true, Ordering::AcqRel) {
            return;
        }
        if let Some(scheduler) = self.scheduler.upgrade() {
            lock(&scheduler.ready).push_back(Arc::clone(self));
        } else {
            self.queued.store(false, Ordering::Release);
        }
    }

    fn poll(self: Arc<Self>) {
        self.queued.store(false, Ordering::Release);
        let waker = Waker::from(Arc::clone(&self));
        let mut context = Context::from_waker(&waker);
        let mut slot = lock(&self.future);
        let Some(future) = slot.as_mut() else {
            return;
        };
        if future.as_mut().poll(&mut context).is_ready() {
            slot.take();
            lock(&self.on_abort).take();
        }
    }
}

impl Wake for Task {
    fn wake(self: Arc<Self>) {
        self.schedule();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.schedule();
    }
}

/// A task or executor run could not complete normally.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunError {
    /// The executor has no runnable task capable of completing the root future.
    Stalled,
    /// The root task was cancelled before it returned a value.
    Cancelled,
}

/// A task was cancelled before it returned a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaskCancelled;

impl std::fmt::Display for TaskCancelled {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("task cancelled")
    }
}

impl std::error::Error for TaskCancelled {}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spawns_and_joins_a_child_from_the_root_future() {
        let mut executor = Executor::new();
        let spawner = executor.spawner();
        let result = executor
            .run(async move {
                let child = spawner.spawn(async { 41_i64 });
                child.await.unwrap() + 1
            })
            .unwrap();

        assert_eq!(result, 42);
    }

    #[test]
    fn polls_a_self_waking_future_again_on_the_next_turn() {
        struct WakeOnce(bool);

        impl Future for WakeOnce {
            type Output = ();

            fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<()> {
                if self.0 {
                    Poll::Ready(())
                } else {
                    self.0 = true;
                    context.waker().wake_by_ref();
                    Poll::Pending
                }
            }
        }

        let mut executor = Executor::new();
        assert_eq!(executor.run(WakeOnce(false)), Ok(()));
    }

    #[test]
    fn reports_a_stalled_root_without_spinning() {
        let mut executor = Executor::new();
        assert_eq!(
            executor.run(std::future::pending::<()>()),
            Err(RunError::Stalled)
        );
    }

    #[test]
    fn drops_a_pending_future_that_retains_its_waker_on_stall() {
        use std::sync::atomic::AtomicBool;

        struct RetainWaker {
            waker: Option<Waker>,
            dropped: Arc<AtomicBool>,
        }

        impl Future for RetainWaker {
            type Output = ();

            fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<()> {
                self.get_mut().waker = Some(context.waker().clone());
                Poll::Pending
            }
        }

        impl Drop for RetainWaker {
            fn drop(&mut self) {
                self.dropped.store(true, Ordering::Release);
            }
        }

        let dropped = Arc::new(AtomicBool::new(false));
        let mut executor = Executor::new();
        assert_eq!(
            executor.run(RetainWaker {
                waker: None,
                dropped: Arc::clone(&dropped),
            }),
            Err(RunError::Stalled)
        );
        assert!(dropped.load(Ordering::Acquire));
    }

    #[test]
    fn resolves_join_handles_when_the_executor_cancels_pending_tasks() {
        let mut executor = Executor::new();
        let pending = executor.spawner().spawn(std::future::pending::<()>());

        executor.scheduler.cancel_pending();

        assert_eq!(executor.run(pending), Ok(Err(TaskCancelled)));
    }
}
