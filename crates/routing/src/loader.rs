use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

use crate::request::request_error;
use crate::{
    Decision, Error, Location, Match, MatchPlan, Params, Result, RouteId, RouteKey, RouteParams,
    RouterHandle, Routes,
};

pub type LoaderFuture = Pin<Box<dyn Future<Output = Result>>>;

/// Synchronous route-level loader invocation context.
pub struct LoaderContext<'a, Ctx, P> {
    pub context: &'a Ctx,
    pub location: &'a Location,
    pub id: RouteId,
    pub depth: usize,
    pub params: &'a P,
    pub raw_params: &'a Params,
}

/// Asynchronous route-level loader invocation context with owned handles.
pub struct AsyncLoaderContext<Ctx, P> {
    pub context: Ctx,
    pub location: Location,
    pub id: RouteId,
    pub depth: usize,
    pub params: Rc<P>,
    pub raw_params: Params,
}

type SyncErased<Ctx> = Rc<dyn Fn(&Ctx, &Location, RouteId, usize, &Rc<dyn Any>, &Params) -> Result>;
type AsyncErased<Ctx> =
    Rc<dyn Fn(Ctx, Location, RouteId, usize, Rc<dyn Any>, Params) -> LoaderFuture>;

enum Entry<Ctx> {
    Sync(SyncErased<Ctx>),
    Async(AsyncErased<Ctx>),
}

impl<Ctx> Clone for Entry<Ctx> {
    fn clone(&self) -> Self {
        match self {
            Self::Sync(loader) => Self::Sync(loader.clone()),
            Self::Async(loader) => Self::Async(loader.clone()),
        }
    }
}

/// Declarative, typed route-level data prefetching table.
///
/// Keeps application services (`Ctx`, such as `Resources`, database handles or
/// client stores) explicit and decoupled from shareable [`Routes`] metadata.
pub struct RouteLoaders<Ctx> {
    routes: Routes,
    entries: Rc<BTreeMap<RouteId, Entry<Ctx>>>,
}

impl<Ctx> Clone for RouteLoaders<Ctx> {
    fn clone(&self) -> Self {
        Self {
            routes: self.routes.clone(),
            entries: self.entries.clone(),
        }
    }
}

impl<Ctx: 'static> RouteLoaders<Ctx> {
    pub fn new(routes: Routes) -> Self {
        Self {
            routes,
            entries: Rc::new(BTreeMap::new()),
        }
    }

    pub fn routes(&self) -> &Routes {
        &self.routes
    }

    fn check_registration<P: RouteParams>(&self, key: RouteKey<P>) -> Result {
        if !self.routes.contains(key) {
            if self.routes.contains_id(key.id) {
                return Err(Error::WrongParamType);
            }
            return Err(Error::UnknownRoute(key.id.0.into()));
        }
        if self.entries.contains_key(&key.id) {
            return Err(Error::Definition("duplicate loader".into()));
        }
        Ok(())
    }

    /// Register a synchronous loader for `key`, executed in outer-to-inner match order.
    pub fn route<P: RouteParams>(
        mut self,
        key: RouteKey<P>,
        loader: impl Fn(LoaderContext<'_, Ctx, P>) -> Result + 'static,
    ) -> Result<Self> {
        self.check_registration(key)?;
        Rc::make_mut(&mut self.entries).insert(
            key.id,
            Entry::Sync(Rc::new(
                move |context, location, id, depth, value, raw_params| {
                    let params = value.downcast_ref::<P>().ok_or(Error::WrongParamType)?;
                    loader(LoaderContext {
                        context,
                        location,
                        id,
                        depth,
                        params,
                        raw_params,
                    })
                },
            )),
        );
        Ok(self)
    }

    /// Register an asynchronous loader for `key`, executed in outer-to-inner match order.
    pub fn async_route<P: RouteParams>(
        mut self,
        key: RouteKey<P>,
        loader: impl Fn(AsyncLoaderContext<Ctx, P>) -> LoaderFuture + 'static,
    ) -> Result<Self> {
        self.check_registration(key)?;
        Rc::make_mut(&mut self.entries).insert(
            key.id,
            Entry::Async(Rc::new(
                move |context, location, id, depth, value, raw_params| {
                    let Ok(params) = value.downcast::<P>() else {
                        return Box::pin(async { Err(Error::WrongParamType) });
                    };
                    loader(AsyncLoaderContext {
                        context,
                        location,
                        id,
                        depth,
                        params,
                        raw_params,
                    })
                },
            )),
        );
        Ok(self)
    }

    fn validate_plan(&self, plan: &MatchPlan) -> Result {
        for matched in &plan.chain {
            if !self.routes.contains_id(matched.id) {
                return Err(Error::UnknownRoute(matched.id.0.into()));
            }
        }
        Ok(())
    }

    /// Whether any route in `plan.chain` registered an `async_route` loader.
    pub fn has_async_for(&self, plan: &MatchPlan) -> bool {
        plan.chain
            .iter()
            .any(|matched| matches!(self.entries.get(&matched.id), Some(Entry::Async(_))))
    }

    /// Run all registered synchronous loaders along `plan.chain` from outer layout to leaf.
    /// Returns [`Error::AsyncRequired`] before invoking any loader if a matched route is async.
    pub fn run(&self, location: &Location, plan: &MatchPlan, context: &Ctx) -> Result<usize> {
        self.run_while(location, plan, context, || true)
    }

    fn run_while(
        &self,
        location: &Location,
        plan: &MatchPlan,
        context: &Ctx,
        mut is_fresh: impl FnMut() -> bool,
    ) -> Result<usize> {
        self.validate_plan(plan)?;
        if self.has_async_for(plan) {
            return Err(Error::AsyncRequired);
        }
        let mut executed = 0;
        for (depth, Match { id, params, value }) in plan.chain.iter().enumerate() {
            if !is_fresh() {
                break;
            }
            if let Some(Entry::Sync(loader)) = self.entries.get(id) {
                loader(context, location, *id, depth, value, params)?;
                executed += 1;
            }
        }
        Ok(executed)
    }

    /// Run synchronous and asynchronous loaders along `plan.chain` from outer layout to leaf.
    pub async fn run_async(
        &self,
        location: &Location,
        plan: &MatchPlan,
        context: Ctx,
    ) -> Result<usize>
    where
        Ctx: Clone,
    {
        self.run_async_while(location, plan, context, || true).await
    }

    async fn run_async_while(
        &self,
        location: &Location,
        plan: &MatchPlan,
        context: Ctx,
        mut is_fresh: impl FnMut() -> bool,
    ) -> Result<usize>
    where
        Ctx: Clone,
    {
        self.validate_plan(plan)?;
        let mut executed = 0;
        for (depth, matched) in plan.chain.iter().enumerate() {
            if !is_fresh() {
                break;
            }
            match self.entries.get(&matched.id) {
                None => {}
                Some(Entry::Sync(loader)) => {
                    loader(
                        &context,
                        location,
                        matched.id,
                        depth,
                        &matched.value,
                        &matched.params,
                    )?;
                    executed += 1;
                }
                Some(Entry::Async(loader)) => {
                    loader(
                        context.clone(),
                        location.clone(),
                        matched.id,
                        depth,
                        matched.value.clone(),
                        matched.params.clone(),
                    )
                    .await?;
                    executed += 1;
                }
            }
        }
        Ok(executed)
    }

    /// Resolve an incoming request and, on a `200 OK` match without redirect or guard denial,
    /// run matching synchronous loaders before returning the HTTP-neutral
    /// [`crate::RequestResolution`].
    pub fn resolve_and_load(
        &self,
        request: &crate::RequestLocation,
        context: &Ctx,
        mut guard: impl FnMut(&Location, &MatchPlan) -> Result<Decision>,
    ) -> crate::RequestResolution {
        let mut accepted_plan = None;
        let resolution = request.resolve_with(&self.routes, |location, plan| {
            let decision = guard(location, plan)?;
            if matches!(decision, Decision::Allow) {
                accepted_plan = Some(plan.clone());
            }
            Ok(decision)
        });
        if resolution.status == 200
            && resolution.redirect.is_none()
            && resolution.error.is_none()
            && let Some(plan) = accepted_plan
            && let Err(error) = self.run(&resolution.location, &plan, context)
        {
            return request_error(resolution.location, error);
        }
        resolution
    }

    /// Resolve an incoming request and, on a `200 OK` match without redirect or guard denial,
    /// await matching synchronous and asynchronous loaders before returning
    /// [`crate::RequestResolution`].
    pub async fn resolve_and_load_async(
        &self,
        request: &crate::RequestLocation,
        context: Ctx,
        mut guard: impl FnMut(&Location, &MatchPlan) -> Result<Decision>,
    ) -> crate::RequestResolution
    where
        Ctx: Clone,
    {
        let mut accepted_plan = None;
        let resolution = request.resolve_with(&self.routes, |location, plan| {
            let decision = guard(location, plan)?;
            if matches!(decision, Decision::Allow) {
                accepted_plan = Some(plan.clone());
            }
            Ok(decision)
        });
        if resolution.status == 200
            && resolution.redirect.is_none()
            && resolution.error.is_none()
            && let Some(plan) = accepted_plan
            && let Err(error) = self.run_async(&resolution.location, &plan, context).await
        {
            return request_error(resolution.location, error);
        }
        resolution
    }

    /// Observe `router` under `scope` and run matching loaders whenever a new error-free
    /// navigation revision commits. Superseding navigations or `scope` disposal cancel
    /// any in-flight asynchronous loader work without invoking `on_error`.
    pub fn attach(
        &self,
        scope: &glory_core::Scope,
        router: RouterHandle,
        context: Ctx,
        on_error: impl FnMut(Error) + 'static,
    ) -> Result
    where
        Ctx: Clone,
    {
        if !scope.is_alive() {
            return Err(Error::Gone);
        }
        scope.owner().check_write()?;
        if router.runtime()? != scope.runtime() {
            return Err(Error::WrongRuntime);
        }
        if !self.routes.same_table(&router.routes()?) {
            return Err(Error::Definition(
                "Router and RouteLoaders must share Routes".into(),
            ));
        }
        let parent = Rc::new(scope.child());
        let parent_id = parent.id();
        let active_flight: Rc<RefCell<Option<glory_core::Scope>>> = Rc::new(RefCell::new(None));
        let seen_revision: Rc<Cell<Option<u64>>> = Rc::new(Cell::new(None));
        let errors = Rc::new(RefCell::new(Box::new(on_error) as Box<dyn FnMut(Error)>));
        let loaders = self.clone();

        let flight_cleanup = active_flight.clone();
        let parent_cleanup = parent.clone();
        scope.on_cleanup(move || {
            if let Some(flight) = flight_cleanup.borrow_mut().take() {
                flight.owner().dispose();
            }
            parent_cleanup.owner().dispose();
        })?;

        let parent_for_effect = parent.clone();
        parent.effect(move || {
            if !parent_id.is_alive() {
                return;
            }
            let Ok(snapshot) = router.snapshot() else {
                return;
            };
            if seen_revision.get() == Some(snapshot.revision) {
                return;
            }
            seen_revision.set(Some(snapshot.revision));
            if let Some(previous) = active_flight.borrow_mut().take() {
                previous.owner().dispose();
            }
            if snapshot.error.is_some() {
                return;
            }
            let expected_revision = snapshot.revision;
            if !loaders.has_async_for(&snapshot.plan) {
                let router_for_sync = router.clone();
                let outcome = glory_core::untracked(|| {
                    loaders.run_while(&snapshot.entry.location, &snapshot.plan, &context, || {
                        is_revision_fresh(&router_for_sync, expected_revision, parent_id)
                    })
                });
                if let Err(error) = outcome
                    && is_revision_fresh(&router, expected_revision, parent_id)
                {
                    (errors.borrow_mut())(error);
                }
                return;
            }
            let flight = parent_for_effect.child();
            let flight_id = flight.id();
            let loaders = loaders.clone();
            let location = snapshot.entry.location.clone();
            let plan = snapshot.plan.clone();
            let ctx = context.clone();
            let callback = errors.clone();
            let router_for_steps = router.clone();
            let inner: LoaderFuture = Box::pin(async move {
                loaders
                    .run_async_while(&location, &plan, ctx, || {
                        flight_id.is_alive()
                            && is_revision_fresh(&router_for_steps, expected_revision, parent_id)
                    })
                    .await
                    .map(|_| ())
            });
            let spawn_result = flight.spawn(AttachedLoaderFuture {
                inner: Some(inner),
                router: router.clone(),
                expected_revision,
                parent_id,
                flight_id,
                callback,
            });
            match spawn_result {
                Ok(_) => {
                    *active_flight.borrow_mut() = Some(flight);
                }
                Err(error) => {
                    flight.owner().dispose();
                    if is_revision_fresh(&router, expected_revision, parent_id) {
                        (errors.borrow_mut())(error.into());
                    }
                }
            }
        });
        Ok(())
    }
}

fn is_revision_fresh(
    router: &RouterHandle,
    expected_revision: u64,
    parent_id: glory_core::InstanceId,
) -> bool {
    parent_id.is_alive()
        && router
            .current()
            .is_ok_and(|snapshot| snapshot.revision == expected_revision)
}

struct AttachedLoaderFuture {
    inner: Option<LoaderFuture>,
    router: RouterHandle,
    expected_revision: u64,
    parent_id: glory_core::InstanceId,
    flight_id: glory_core::InstanceId,
    callback: Rc<RefCell<Box<dyn FnMut(Error)>>>,
}

impl AttachedLoaderFuture {
    fn is_current(&self) -> bool {
        self.flight_id.is_alive()
            && is_revision_fresh(&self.router, self.expected_revision, self.parent_id)
    }
}

impl Future for AttachedLoaderFuture {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if !self.is_current() {
            self.inner = None;
            return Poll::Ready(());
        }
        let Some(inner) = self.inner.as_mut() else {
            return Poll::Ready(());
        };
        match inner.as_mut().poll(cx) {
            Poll::Pending => {
                if !self.is_current() {
                    self.inner = None;
                    return Poll::Ready(());
                }
                Poll::Pending
            }
            Poll::Ready(result) => {
                self.inner = None;
                if let Err(error) = result
                    && self.is_current()
                {
                    (self.callback.borrow_mut())(error);
                }
                Poll::Ready(())
            }
        }
    }
}
