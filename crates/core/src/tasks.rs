//! Owner-scoped local tasks, foreground/background accounting, and untracked
//! cancellation outside graph borrows.
use std::future::Future;
use std::marker::PhantomData;
use std::rc::Rc;

use glory_render::profile::Phase;

use super::{
    AccessError, Cancel, LocalFuture, OwnerHandle, State, allow_creation, enter_owner, lookup,
    untracked,
};
use crate::RuntimeId;
use crate::arena::Key;

pub(super) struct TaskState {
    pub(super) owner: Key,
    pub(super) background: bool,
    pub(super) cancel: Option<Cancel>,
}

impl State {
    pub(super) fn remove_task(&mut self, key: Key) -> Option<TaskState> {
        let task = self.tasks.remove(key)?;
        if task.background {
            self.background_tasks = self.background_tasks.saturating_sub(1);
        }
        if let Some(owner) = self.owners.get_mut(task.owner) {
            owner.tasks.remove(&key);
        }
        Some(task)
    }
}

impl OwnerHandle {
    pub(super) fn task_with_kind(self, background: bool) -> Task {
        allow_creation().expect("task creation is not allowed in a pure computation");
        let state = lookup(self.runtime).expect("live runtime");
        let mut state = state.borrow_mut();
        assert!(state.owners.get(self.key).is_some(), "live owner");
        let key = state.tasks.insert(TaskState {
            owner: self.key,
            background,
            cancel: None,
        });
        if background {
            state.background_tasks += 1;
        }
        state
            .owners
            .get_mut(self.key)
            .expect("live owner")
            .tasks
            .insert(key);
        Task {
            token: TaskToken {
                runtime: self.runtime,
                key,
                local: PhantomData,
            },
            detached: false,
        }
    }

    pub(crate) fn spawn(
        self,
        future: impl Future<Output = ()> + 'static,
    ) -> Result<TaskToken, AccessError> {
        self.spawn_with_kind(future, false)
    }

    pub(crate) fn spawn_with_kind(
        self,
        future: impl Future<Output = ()> + 'static,
        background: bool,
    ) -> Result<TaskToken, AccessError> {
        allow_creation()?;
        let state = lookup(self.runtime)?;
        if state.borrow().owners.get(self.key).is_none() {
            return Err(AccessError::Disposed);
        }
        let host = state.borrow().host.clone().ok_or(AccessError::NoHost)?;
        let task = self.task_with_kind(background);
        let token = task.token();
        struct Completion(TaskToken);
        impl Drop for Completion {
            fn drop(&mut self) {
                finish_task(self.0, false);
            }
        }
        let boxed: LocalFuture = Box::pin(async move {
            let _completion = Completion(token);
            if token.is_current() {
                let mut future = Box::pin(future);
                std::future::poll_fn(move |context| {
                    let Ok(state) = lookup(token.runtime) else {
                        return std::task::Poll::Ready(());
                    };
                    let owner = state.borrow().tasks.get(token.key).map(|task| task.owner);
                    let Some(owner) = owner else {
                        return std::task::Poll::Ready(());
                    };
                    let profile = state.borrow().profile.clone();
                    let _span = profile.map(|profile| profile.span(Phase::Task));
                    enter_owner(token.runtime, owner, || future.as_mut().poll(context))
                })
                .await;
            }
        });
        let cancel = if background {
            host.spawn_background(boxed)
        } else {
            host.spawn(boxed)
        }
        .map_err(AccessError::Host)?;
        let mut cancel = Some(cancel);
        if let Some(task) = state.borrow_mut().tasks.get_mut(token.key) {
            task.cancel = cancel.take();
        }
        if let Some(cancel) = cancel {
            cancel();
        }
        Ok(task.detach())
    }
}

#[derive(Clone, Copy, Debug)]
pub struct TaskToken {
    runtime: RuntimeId,
    key: Key,
    local: PhantomData<Rc<()>>,
}
impl TaskToken {
    pub fn is_current(self) -> bool {
        lookup(self.runtime).is_ok_and(|state| state.borrow().tasks.get(self.key).is_some())
    }
    pub fn commit<R>(self, f: impl FnOnce() -> R) -> Result<R, AccessError> {
        let state = lookup(self.runtime)?;
        let owner = state
            .borrow()
            .tasks
            .get(self.key)
            .ok_or(AccessError::Disposed)?
            .owner;
        Ok(enter_owner(self.runtime, owner, f))
    }
    pub fn cancel(self) {
        finish_task(self, true);
    }
}

pub struct Task {
    token: TaskToken,
    detached: bool,
}
impl Task {
    pub fn token(&self) -> TaskToken {
        self.token
    }
    pub fn on_cancel(&self, cancel: impl FnOnce() + 'static) -> Result<(), AccessError> {
        let state = lookup(self.token.runtime)?;
        let mut state = state.borrow_mut();
        let task = state
            .tasks
            .get_mut(self.token.key)
            .ok_or(AccessError::Disposed)?;
        let previous = task.cancel.take();
        task.cancel = Some(Box::new(move || {
            if let Some(previous) = previous {
                previous();
            }
            cancel();
        }));
        Ok(())
    }
    pub fn detach(mut self) -> TaskToken {
        self.detached = true;
        self.token
    }
    pub fn complete(mut self) {
        finish_task(self.token, false);
        self.detached = true;
    }
}
impl Drop for Task {
    fn drop(&mut self) {
        if !self.detached {
            finish_task(self.token, true);
        }
    }
}

pub(super) fn finish_task(token: TaskToken, cancel: bool) {
    if let Ok(state) = lookup(token.runtime) {
        let task = state.borrow_mut().remove_task(token.key);
        if cancel
            && let Some(task) = task
            && let Some(cancel) = task.cancel
        {
            untracked(|| enter_owner(token.runtime, task.owner, cancel));
        }
    }
}
