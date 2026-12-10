#![cfg(not(target_arch = "wasm32"))]

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use glory_core::Runtime;
use glory_core::executor::Executor;
use glory_routing::{
    Decision, Error, Location, MemoryHistory, Params, RequestLocation, RouteDef, RouteKey,
    RouteLoaders, RouteParams, Router, Routes,
};

#[derive(Clone, Debug, PartialEq, Eq)]
struct UserParams(u32);

impl RouteParams for UserParams {
    fn decode(params: &Params) -> glory_routing::Result<Self> {
        params.required::<u32>("id").map(Self)
    }
    fn encode(&self) -> glory_routing::Result<Params> {
        let mut params = Params::default();
        params.insert("id", self.0.to_string());
        Ok(params)
    }
}

fn block_on<F: Future>(future: F) -> F::Output {
    let mut cx = Context::from_waker(Waker::noop());
    let mut pinned = std::pin::pin!(future);
    match pinned.as_mut().poll(&mut cx) {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("expected ready test future"),
    }
}

fn sample_routes() -> (Routes, RouteKey<()>, RouteKey<UserParams>, RouteKey<()>) {
    let shell = RouteKey::<()>::new("shell");
    let user = RouteKey::<UserParams>::new("user");
    let profile = RouteKey::<()>::new("profile");
    let routes =
        Routes::builder()
            .root(RouteDef::layout(shell, "").child(
                RouteDef::layout(user, "users/:id").child(RouteDef::new(profile, "profile")),
            ))
            .finish()
            .unwrap();
    (routes, shell, user, profile)
}

#[test]
fn validates_registrations_and_runs_outer_to_inner_sync_and_async_loaders() {
    let (routes, shell, user, profile) = sample_routes();
    let missing = RouteKey::<()>::new("unknown");
    let wrong_type = RouteKey::<()>::new("user");

    assert_eq!(
        RouteLoaders::<()>::new(routes.clone())
            .route(missing, |_| Ok(()))
            .err(),
        Some(Error::UnknownRoute("unknown".into()))
    );
    assert_eq!(
        RouteLoaders::<()>::new(routes.clone())
            .route(wrong_type, |_| Ok(()))
            .err(),
        Some(Error::WrongParamType)
    );
    assert_eq!(
        RouteLoaders::<()>::new(routes.clone())
            .route(shell, |_| Ok(()))
            .unwrap()
            .async_route(shell, |_| Box::pin(async { Ok(()) }))
            .err(),
        Some(Error::Definition("duplicate loader".into()))
    );

    let log: Rc<RefCell<Vec<String>>> = Rc::default();
    let sync_loaders = RouteLoaders::new(routes.clone())
        .route(
            shell,
            |ctx: glory_routing::LoaderContext<'_, Rc<RefCell<Vec<String>>>, ()>| {
                ctx.context
                    .borrow_mut()
                    .push(format!("{}:{}", ctx.depth, ctx.id.0));
                Ok(())
            },
        )
        .unwrap()
        .route(user, |ctx| {
            ctx.context
                .borrow_mut()
                .push(format!("{}:{}:{}", ctx.depth, ctx.id.0, ctx.params.0));
            Ok(())
        })
        .unwrap();

    let loc = Location::parse("/users/42/profile").unwrap();
    let plan = routes.resolve(&loc).unwrap();
    // Leaf `profile` intentionally omits a loader; opt-in chain skips it cleanly.
    assert_eq!(sync_loaders.run(&loc, &plan, &log), Ok(2));
    assert_eq!(
        *log.borrow(),
        vec!["0:shell".to_owned(), "1:user:42".to_owned()]
    );

    log.borrow_mut().clear();
    let mixed = sync_loaders
        .async_route(profile, |ctx| {
            Box::pin(async move {
                ctx.context.borrow_mut().push(format!(
                    "{}:{}:{}",
                    ctx.depth,
                    ctx.id.0,
                    ctx.location.path()
                ));
                Ok(())
            })
        })
        .unwrap();
    // Sync `run` rejects before executing earlier synchronous loaders in the chain.
    assert_eq!(mixed.run(&loc, &plan, &log), Err(Error::AsyncRequired));
    assert!(log.borrow().is_empty());

    assert_eq!(block_on(mixed.run_async(&loc, &plan, log.clone())), Ok(3));
    assert_eq!(
        *log.borrow(),
        vec![
            "0:shell".to_owned(),
            "1:user:42".to_owned(),
            "2:profile:/users/42/profile".to_owned(),
        ]
    );
}

#[test]
fn request_resolution_skips_non_200_and_maps_loader_errors_to_http_status() {
    let (routes, _, user, _) = sample_routes();
    let calls = Rc::new(Cell::new(0usize));
    let loaders = RouteLoaders::new(routes.clone())
        .route(
            user,
            |ctx: glory_routing::LoaderContext<'_, Rc<Cell<usize>>, UserParams>| {
                ctx.context.set(ctx.context.get() + 1);
                if ctx.params.0 == 403 {
                    return Err(Error::Denied(403));
                }
                if ctx.params.0 == 404 {
                    return Err(Error::Denied(404));
                }
                Ok(())
            },
        )
        .unwrap();

    let ok_req = RequestLocation::parse("/users/7/profile").unwrap();
    let ok_res = loaders.resolve_and_load(&ok_req, &calls, |_, _| Ok(Decision::Allow));
    assert_eq!(ok_res.status, 200);
    assert_eq!(calls.get(), 1);

    let denied_res = loaders.resolve_and_load(
        &RequestLocation::parse("/users/403/profile").unwrap(),
        &calls,
        |_, _| Ok(Decision::Allow),
    );
    assert_eq!(denied_res.status, 403);
    assert_eq!(denied_res.error, Some(Error::Denied(403)));
    assert_eq!(calls.get(), 2);

    let missing_entity = loaders.resolve_and_load(
        &RequestLocation::parse("/users/404/profile").unwrap(),
        &calls,
        |_, _| Ok(Decision::Allow),
    );
    assert_eq!(missing_entity.status, 404);
    assert_eq!(missing_entity.error, Some(Error::Denied(404)));
    assert_eq!(calls.get(), 3);

    // Redirects and 404 route misses must not invoke route loaders.
    let redirect_res = loaders.resolve_and_load(&ok_req, &calls, |loc, _| {
        if loc.path() == "/users/7/profile" {
            Ok(Decision::Redirect(
                Location::parse("/users/8/profile").unwrap(),
            ))
        } else {
            Ok(Decision::Allow)
        }
    });
    assert_eq!(redirect_res.status, 302);
    assert_eq!(calls.get(), 3);

    let no_match = loaders.resolve_and_load(
        &RequestLocation::parse("/nowhere").unwrap(),
        &calls,
        |_, _| Ok(Decision::Allow),
    );
    assert_eq!(no_match.status, 404);
    assert_eq!(calls.get(), 3);

    let async_loaders = RouteLoaders::new(routes)
        .async_route(
            user,
            |ctx: glory_routing::AsyncLoaderContext<Rc<Cell<usize>>, UserParams>| {
                Box::pin(async move {
                    ctx.context.set(ctx.context.get() + 10);
                    Ok(())
                })
            },
        )
        .unwrap();
    let async_res = block_on(async_loaders.resolve_and_load_async(
        &ok_req,
        calls.clone(),
        |_, _| Ok(Decision::Allow),
    ));
    assert_eq!(async_res.status, 200);
    assert_eq!(calls.get(), 13);
}

#[test]
fn attached_router_cancels_superseded_async_loaders_and_cleans_up_on_dispose() {
    let (routes, _, user, _) = sample_routes();
    let gate: Rc<RefCell<Option<Waker>>> = Rc::default();
    let dropped_first = Rc::new(Cell::new(false));
    let completed: Rc<RefCell<Vec<u32>>> = Rc::default();
    let errors: Rc<RefCell<Vec<Error>>> = Rc::default();

    struct PendingFirst {
        polled: bool,
        completed: bool,
        gate: Rc<RefCell<Option<Waker>>>,
        dropped: Rc<Cell<bool>>,
    }
    impl Drop for PendingFirst {
        fn drop(&mut self) {
            if !self.completed {
                self.dropped.set(true);
            }
        }
    }
    impl Future for PendingFirst {
        type Output = glory_routing::Result;
        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            if self.polled {
                self.completed = true;
                Poll::Ready(Ok(()))
            } else {
                *self.gate.borrow_mut() = Some(cx.waker().clone());
                self.polled = true;
                Poll::Pending
            }
        }
    }

    let gate_ref = gate.clone();
    let drop_ref = dropped_first.clone();
    let loaders = RouteLoaders::new(routes.clone())
        .async_route(
            user,
            move |ctx: glory_routing::AsyncLoaderContext<Rc<RefCell<Vec<u32>>>, UserParams>| {
                let id = ctx.params.0;
                let completed = ctx.context;
                let gate = gate_ref.clone();
                let dropped = drop_ref.clone();
                Box::pin(async move {
                    if id == 1 {
                        PendingFirst {
                            polled: false,
                            completed: false,
                            gate,
                            dropped,
                        }
                        .await?;
                    }
                    completed.borrow_mut().push(id);
                    Ok(())
                })
            },
        )
        .unwrap();

    let executor = Rc::new(Executor::new(64));
    let runtime = Runtime::with_host(executor.clone());
    let root = runtime.scope();
    let waker = Waker::noop().clone();
    executor.observe(&waker);
    let history = Rc::new(MemoryHistory::new(
        Location::parse("/users/1/profile").unwrap(),
    ));
    let router = Router::new(&root, routes, history).unwrap();
    let handle = router.handle();
    let err_sink = errors.clone();
    loaders
        .attach(&root, handle.clone(), completed.clone(), move |err| {
            err_sink.borrow_mut().push(err);
        })
        .unwrap();

    runtime.flush().unwrap();
    while executor.poll_one() {}
    // User 1 loader yielded Pending; supersede it before waking.
    assert!(completed.borrow().is_empty());
    assert!(!dropped_first.get());

    handle
        .push(Location::parse("/users/2/profile").unwrap())
        .unwrap();
    runtime.flush().unwrap();
    assert!(dropped_first.get());

    if let Some(stale) = gate.borrow_mut().take() {
        stale.wake();
    }
    executor.observe(&waker);
    while executor.poll_one() {}
    assert_eq!(*completed.borrow(), vec![2]);
    assert!(errors.borrow().is_empty());

    root.owner().dispose();
    assert_eq!(executor.len(), 0);
}

#[test]
fn ready_attached_loader_polled_before_flush_drops_without_publishing_or_reporting_error() {
    let (routes, _, user, _) = sample_routes();
    let gate: Rc<RefCell<Option<Waker>>> = Rc::default();
    let dropped_first = Rc::new(Cell::new(false));
    let completed: Rc<RefCell<Vec<u32>>> = Rc::default();
    let errors: Rc<RefCell<Vec<Error>>> = Rc::default();

    struct PendingThenFail {
        polled: bool,
        completed: bool,
        gate: Rc<RefCell<Option<Waker>>>,
        dropped: Rc<Cell<bool>>,
    }
    impl Drop for PendingThenFail {
        fn drop(&mut self) {
            if !self.completed {
                self.dropped.set(true);
            }
        }
    }
    impl Future for PendingThenFail {
        type Output = glory_routing::Result;
        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            if self.polled {
                self.completed = true;
                Poll::Ready(Err(Error::Definition("stale failure".into())))
            } else {
                *self.gate.borrow_mut() = Some(cx.waker().clone());
                self.polled = true;
                Poll::Pending
            }
        }
    }

    let gate_ref = gate.clone();
    let drop_ref = dropped_first.clone();
    let loaders = RouteLoaders::new(routes.clone())
        .async_route(
            user,
            move |ctx: glory_routing::AsyncLoaderContext<Rc<RefCell<Vec<u32>>>, UserParams>| {
                let id = ctx.params.0;
                let completed = ctx.context;
                let gate = gate_ref.clone();
                let dropped = drop_ref.clone();
                Box::pin(async move {
                    if id == 1 {
                        let result = PendingThenFail {
                            polled: false,
                            completed: false,
                            gate,
                            dropped,
                        }
                        .await;
                        completed.borrow_mut().push(id);
                        return result;
                    }
                    completed.borrow_mut().push(id);
                    Ok(())
                })
            },
        )
        .unwrap();

    let executor = Rc::new(Executor::new(64));
    let runtime = Runtime::with_host(executor.clone());
    let root = runtime.scope();
    let waker = Waker::noop().clone();
    executor.observe(&waker);
    let history = Rc::new(MemoryHistory::new(
        Location::parse("/users/1/profile").unwrap(),
    ));
    let router = Router::new(&root, routes, history).unwrap();
    let handle = router.handle();
    let err_sink = errors.clone();
    loaders
        .attach(&root, handle.clone(), completed.clone(), move |err| {
            err_sink.borrow_mut().push(err);
        })
        .unwrap();

    runtime.flush().unwrap();
    while executor.poll_one() {}
    assert!(completed.borrow().is_empty());
    assert!(!dropped_first.get());

    // Simulate host ordering where the old loader wakes, a new navigation commits,
    // and ready executor tasks are polled BEFORE runtime.flush() runs the cancelling effect.
    gate.borrow_mut().take().unwrap().wake();
    executor.observe(&waker);
    handle
        .push(Location::parse("/users/2/profile").unwrap())
        .unwrap();
    while executor.poll_one() {}

    assert!(dropped_first.get());
    assert!(completed.borrow().is_empty());
    assert!(errors.borrow().is_empty());

    runtime.flush().unwrap();
    while executor.poll_one() {}
    assert_eq!(*completed.borrow(), vec![2]);
    assert!(errors.borrow().is_empty());

    root.owner().dispose();
    assert_eq!(executor.len(), 0);
}
