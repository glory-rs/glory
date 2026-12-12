use super::*;

pub(super) type Reply = Box<dyn FnOnce(std::result::Result<QueryValue, RenderError>)>;

pub(super) struct PendingQuery {
    pub(super) owner: InstanceId,
    pub(super) node: NodeId,
    pub(super) query: Query,
    pub(super) applied: u64,
    pub(super) reply: Reply,
    pub(super) cancelled: bool,
}

impl Present {
    pub(super) fn register_query(&mut self, token: QueryToken, pending: PendingQuery) {
        self.node_queries
            .entry(pending.node)
            .or_default()
            .insert(token);
        let owned = self.owners.entry(pending.owner).or_default();
        let first = owned.queries.is_empty();
        owned.queries.insert(token);
        self.query_owner_count += usize::from(first);
        self.queries.insert(token, pending);
    }

    pub(super) fn remove_query(&mut self, token: QueryToken) -> Option<PendingQuery> {
        let pending = self.queries.remove(&token)?;
        if let Some(tokens) = self.node_queries.get_mut(&pending.node) {
            tokens.remove(&token);
            if tokens.is_empty() {
                self.node_queries.remove(&pending.node);
            }
        }
        if let Some(owned) = self.owners.get_mut(&pending.owner) {
            owned.queries.remove(&token);
            if owned.queries.is_empty() {
                self.query_owner_count -= 1;
            }
            if owned.is_empty() {
                self.owners.remove(&pending.owner);
            }
        }
        Some(pending)
    }

    pub(super) fn cancel_node_queries(&mut self, node: NodeId, cancelled: &mut Vec<QueryToken>) {
        if let Some(tokens) = self.node_queries.remove(&node) {
            for token in tokens {
                if let Some(query) = self.queries.get_mut(&token) {
                    query.cancelled = true;
                    cancelled.push(token);
                }
            }
        }
    }
}

impl Session {
    pub(super) fn reply_to_cancellations(&self) {
        const BATCH: usize = 1024;
        let cancelled = {
            // Detach a bounded FIFO prefix before callbacks can enqueue more work.
            let mut queue = self.cancelled_queries.borrow_mut();
            if queue.len() <= BATCH {
                std::mem::take(&mut *queue)
            } else {
                queue.drain(..BATCH).collect()
            }
        };
        for token in cancelled {
            let pending = self.present.borrow_mut().remove_query(token);
            if let Some(pending) = pending {
                let node = pending.node;
                self.reply(pending, Err(RenderError::NodeGone(node)));
            }
        }
    }

    pub(super) fn reply(
        &self,
        pending: PendingQuery,
        result: std::result::Result<QueryValue, RenderError>,
    ) {
        if let Err(error) = glory_core::untracked(|| {
            self.runtime
                .enter(pending.owner, || (pending.reply)(result))
        }) && error != AccessError::Disposed
        {
            self.report(error.into());
        }
    }

    pub(super) fn complete_query(
        &self,
        token: QueryToken,
        applied: u64,
        result: std::result::Result<QueryValue, RenderError>,
    ) {
        let pending = self.present.borrow_mut().remove_query(token);
        if let Some(pending) = pending {
            let result = if pending.cancelled {
                Err(RenderError::NodeGone(pending.node))
            } else if applied != pending.applied {
                Err(RenderError::QueryWatermark {
                    expected: pending.applied,
                    applied,
                })
            } else {
                result.and_then(|value| {
                    pending.query.validate_response(&value)?;
                    // An earlier event in this already-drained tick
                    // may have cleared/replaced a selected grant.
                    // File bodies and preview addresses require the
                    // current token even after host completion.
                    if let Query::FileRead(glory_render::FileRead { file, .. })
                    | Query::FilePreview(file) = pending.query
                    {
                        self.present.borrow().tree.selected_file(file)?;
                    }
                    Ok(value)
                })
            };
            self.reply(pending, result);
        }
    }

    pub(super) fn request(
        &self,
        owner: InstanceId,
        query: Query,
        reply: Reply,
    ) -> Result<QueryToken> {
        self.runtime.enter(owner, || ())?;
        self.flush()?; // Mandatory query barrier; it may dispose the requester.
        self.runtime.enter(owner, || ())?;
        let token = {
            let mut present = self.present.borrow_mut();
            present.tree.node(query.node())?;
            let token = QueryToken(present.next_query);
            present.next_query = present
                .next_query
                .checked_add(1)
                .expect("query identity exhausted");
            token
        };
        self.renderer.borrow_mut().request(query, token)?;
        {
            let mut present = self.present.borrow_mut();
            present.register_query(
                token,
                PendingQuery {
                    owner,
                    node: query.node(),
                    query,
                    applied: self.applied.get(),
                    reply,
                    cancelled: false,
                },
            );
        }
        Ok(token)
    }
}

impl Scope {
    /// Observe bounds at a committed barrier on hosts with an immediate read.
    /// On other hosts, request `Query::Bounds` for a queued response.
    pub fn bounds_now(&self, node: NodeId) -> Result<Option<glory_render::Rect>> {
        let session = self.session()?;
        session.flush()?;
        session.runtime.enter(self.id(), || ())?;
        let query = Query::Bounds(node);
        query.validate_target(session.present.borrow().tree.node(node)?.descriptor.view())?;
        let bounds = session.renderer.borrow_mut().bounds_now(node).transpose()?;
        if let Some(rect) = bounds {
            query.validate_response(&QueryValue::Bounds(rect))?;
        }
        Ok(bounds)
    }

    /// Flush before observing a host value. The reply executes under this
    /// Scope's Owner, independent of the target's Owner or the pump caller.
    /// Scope disposal drops its waiters without calling user code; a removed
    /// target completes a still-live request with NodeGone. No Scope is retained.
    pub fn request(
        &self,
        query: Query,
        reply: impl FnOnce(std::result::Result<QueryValue, RenderError>) + 'static,
    ) -> Result<QueryToken> {
        self.session()?.request(self.id(), query, Box::new(reply))
    }

    /// Revoke this Scope's pending reply without attempting to undo host work.
    /// Tokens are local to their App. Missing/completed tokens return false;
    /// another live Scope's token is rejected before either index is changed.
    pub fn cancel_request(&self, token: QueryToken) -> Result<bool> {
        let session = self.session()?;
        let pending = {
            let mut present = session.present.borrow_mut();
            match present.queries.get(&token) {
                None => return Ok(false),
                Some(query) if query.owner != self.id() => {
                    return Err(RenderError::InvalidProps(
                        "query cancellation requires its requesting Scope",
                    )
                    .into());
                }
                Some(_) => present.remove_query(token),
            }
        };
        let removed = pending.is_some();
        // Arbitrary captured destructors may write or reenter this registry.
        session
            .runtime
            .enter(self.id(), || glory_core::untracked(|| drop(pending)))?;
        Ok(removed)
    }
}

impl App {
    /// Application-lifetime observation. Use Scope::request for widget/row
    /// waiters that must be released when their requesting Scope is disposed.
    pub fn request(
        &self,
        query: Query,
        reply: impl FnOnce(std::result::Result<QueryValue, RenderError>) + 'static,
    ) -> Result<QueryToken> {
        self.root.request(query, reply)
    }

    pub fn cancel_request(&self, token: QueryToken) -> Result<bool> {
        self.root.cancel_request(token)
    }
}
