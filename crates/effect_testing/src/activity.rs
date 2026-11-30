use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, Wake, Waker};

use effect_rt::BoxFuture;

/// How many fiber tasks are running or woken and waiting to run.
#[derive(Debug, Default)]
pub(crate) struct Activity {
    active: AtomicUsize,
}

impl Activity {
    pub(crate) fn active(&self) -> usize {
        self.active.load(Ordering::SeqCst)
    }

    fn started(&self) {
        self.active.fetch_add(1, Ordering::SeqCst);
    }

    fn stopped(&self) {
        self.active.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Where a tracked task is between polls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    /// Woken (or new) and waiting for its next poll: counted as active.
    Woken,
    /// Being polled: counted as active.
    Running,
    /// Being polled and already woken again, so it stays active after this poll.
    RunningNotified,
    /// Waiting for a wake-up: not counted.
    Parked,
    /// Finished: not counted.
    Done,
}

#[derive(Debug)]
struct TaskState {
    status: Mutex<Status>,
    activity: Arc<Activity>,
}

impl TaskState {
    fn transition(&self, next: impl FnOnce(Status) -> Status) {
        let mut status = self.status.lock().unwrap_or_else(PoisonError::into_inner);
        let (before, after) = (*status, next(*status));
        *status = after;
        match (counted(before), counted(after)) {
            (false, true) => self.activity.started(),
            (true, false) => self.activity.stopped(),
            _ => {}
        }
    }
}

const fn counted(status: Status) -> bool {
    matches!(status, Status::Woken | Status::Running | Status::RunningNotified)
}

/// Forwards wake-ups to the task's real waker after marking the task active.
struct TrackedWaker {
    state: Arc<TaskState>,
    inner: Waker,
}

impl Wake for TrackedWaker {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.state.transition(|status| match status {
            Status::Parked => Status::Woken,
            Status::Running => Status::RunningNotified,
            other => other,
        });
        self.inner.wake_by_ref();
    }
}

/// A fiber task whose running, parking, and waking keep `Activity` up to date.
pub(crate) struct Tracked {
    task: BoxFuture<()>,
    state: Arc<TaskState>,
}

impl Tracked {
    pub(crate) fn new(task: BoxFuture<()>, activity: &Arc<Activity>) -> Self {
        activity.started();
        let state = TaskState { status: Mutex::new(Status::Woken), activity: Arc::clone(activity) };
        Self { task, state: Arc::new(state) }
    }
}

impl Future for Tracked {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        self.state.transition(|_| Status::Running);
        let waker = Waker::from(Arc::new(TrackedWaker {
            state: Arc::clone(&self.state),
            inner: cx.waker().clone(),
        }));
        let polled = self.task.as_mut().poll(&mut Context::from_waker(&waker));
        self.state.transition(|status| match (polled.is_ready(), status) {
            (true, _) => Status::Done,
            (false, Status::RunningNotified) => Status::Woken,
            (false, _) => Status::Parked,
        });
        polled
    }
}

impl Drop for Tracked {
    fn drop(&mut self) {
        self.state.transition(|_| Status::Done);
    }
}
