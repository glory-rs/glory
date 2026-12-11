use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::future::Future;
use std::rc::Rc;

use glory_routing::{
    Error, Location, MatchPlan, PreparationFuture, Result, RouteId, RouteKey, RouteParams, Routes,
};

type Load = Box<dyn Fn() -> Option<PreparationFuture>>;

/// Deferred code for browser routes, keyed against the normal routing table.
/// Loaders should return reusable code, with per-page state and subscriptions
/// created by the mounted Widget.
pub struct RouteChunks {
    pub(super) routes: Routes,
    loads: BTreeMap<RouteId, Load>,
}

/// The successfully loaded value for a route. Clones share the same cache.
pub struct RouteChunk<T> {
    id: RouteId,
    value: Rc<OnceCell<T>>,
}

impl<T> Clone for RouteChunk<T> {
    fn clone(&self) -> Self {
        Self {
            id: self.id,
            value: self.value.clone(),
        }
    }
}

impl<T> RouteChunk<T> {
    /// Read the loaded value in a synchronous route factory.
    pub fn get(&self) -> Result<&T> {
        self.value.get().ok_or_else(|| Error::ChunkLoad {
            route: self.id,
            message: "route chunk has not been prepared".into(),
        })
    }
}

impl RouteChunks {
    pub fn new(routes: Routes) -> Self {
        Self {
            routes,
            loads: BTreeMap::new(),
        }
    }

    /// Associate a fallible loader with a declared route. Failed loads leave
    /// the value empty so a later preparation can retry.
    pub fn route<P, T, F, E>(
        &mut self,
        key: RouteKey<P>,
        load: impl Fn() -> F + 'static,
    ) -> Result<RouteChunk<T>>
    where
        P: RouteParams,
        T: 'static,
        F: Future<Output = std::result::Result<T, E>> + 'static,
        E: std::fmt::Display,
    {
        let id = key.id();
        if !self.routes.contains(key) {
            return Err(Error::UnknownRoute(id.0.into()));
        }
        if self.loads.contains_key(&id) {
            return Err(Error::Definition(format!(
                "duplicate route chunk: {}",
                id.0
            )));
        }
        let value = Rc::new(OnceCell::new());
        let cached = value.clone();
        let load = Rc::new(load);
        self.loads.insert(
            id,
            Box::new(move || {
                if cached.get().is_some() {
                    return None;
                }
                let value = cached.clone();
                let load = load.clone();
                Some(Box::pin(async move {
                    let loaded = load().await.map_err(|error| Error::ChunkLoad {
                        route: id,
                        message: error.to_string(),
                    })?;
                    let _ = value.set(loaded);
                    Ok(())
                }))
            }),
        );
        Ok(RouteChunk { id, value })
    }

    /// Preload the matching branch without mounting or changing history.
    /// Nested chunks load in parallel. Unmatched locations use the normal
    /// router fallback and have no chunks to load.
    pub async fn preload(&self, location: &Location) -> Result {
        let plan = match self.routes.resolve(location) {
            Ok(plan) => plan,
            Err(Error::NoMatch) => return Ok(()),
            Err(error) => return Err(error),
        };
        match self.prepare(&plan) {
            Some(future) => future.await,
            None => Ok(()),
        }
    }

    pub(super) fn install(self, router: &glory_routing::RouterHandle) -> Result {
        if self.loads.is_empty() {
            return Ok(());
        }
        router.async_preparation(move |plan| self.prepare(plan))
    }

    fn prepare(&self, plan: &MatchPlan) -> Option<PreparationFuture> {
        let loads: Vec<_> = plan
            .chain
            .iter()
            .filter_map(|matched| self.loads.get(&matched.id).and_then(|load| load()))
            .collect();
        if loads.is_empty() {
            return None;
        }
        Some(Box::pin(async move {
            futures_util::future::try_join_all(loads).await.map(|_| ())
        }))
    }
}
