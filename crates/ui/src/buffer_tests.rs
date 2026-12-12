use super::*;

#[test]
fn query_cancellation_budget_keeps_the_tail_for_the_next_flush() {
    let app = App::memory();
    let target = app.scope().child().unwrap();
    let node = target
        .create(Descriptor::new(glory_render::Props::View))
        .unwrap();
    let calls = Rc::new(Cell::new(0));
    let live = app
        .scope()
        .create(Descriptor::new(glory_render::Props::View))
        .unwrap();
    for index in 0..1025 {
        let count = calls.clone();
        let scope = app.scope().clone();
        app.request(Query::Bounds(node), move |result| {
            assert_eq!(result, Err(RenderError::NodeGone(node)));
            assert_eq!(count.get(), index);
            count.set(count.get() + 1);
            if index == 0 {
                // A nested query barrier must not drain the next batch.
                scope.bounds_now(live).unwrap();
                assert_eq!(count.get(), 1);
            }
        })
        .unwrap();
    }
    target.dispose();
    assert_eq!(
        app.session.flush_with_cancellation_limit(1),
        Err(Error::QueryCancellationLimit {
            rounds: 1,
            pending: 1
        })
    );
    assert_eq!(calls.get(), 1024);
    assert!(app.has_pending_presentation());
    app.flush().unwrap();
    app.pump().unwrap();
    assert_eq!(calls.get(), 1025);
}

#[test]
fn reused_frame_storage_does_not_restore_consumed_payloads_or_grow_across_small_frames() {
    let app = App::memory();
    let id = app
        .scope()
        .create(Descriptor::new(glory_render::Props::View))
        .unwrap();
    app.flush().unwrap();
    let mut stable = None;
    for frame in 0..32 {
        for n in 0..16 {
            app.scope()
                .patch(
                    id,
                    Patch::Name(glory_render::Change::Set(Some(format!("{frame}:{n}")))),
                )
                .unwrap();
        }
        app.flush().unwrap();
        app.pump().unwrap();
        assert!(app.session.present.borrow().commands.is_empty());
        assert!(app.session.command_buffer.take().is_empty());
        let capacity = app.buffer_stats();
        if frame == 3 {
            stable = Some(capacity);
        }
        if frame >= 4 {
            assert_eq!(Some(capacity), stable);
        }
    }
    let huge = 1024 * 1024 / size_of::<Mutation>() + 1;
    for _ in 0..huge {
        app.scope()
            .patch(id, Patch::Name(glory_render::Change::Clear))
            .unwrap();
    }
    app.flush().unwrap();
    assert!(app.buffer_stats().bytes <= 2 * 1024 * 1024);
    assert!(app.session.present.borrow().commands.is_empty());
    assert!(app.session.command_buffer.take().is_empty());
}

#[test]
fn returning_a_detached_batch_preserves_new_queue_contents() {
    let app = App::memory();
    let id = app
        .scope()
        .create(Descriptor::new(glory_render::Props::View))
        .unwrap();
    let mut batch = app.session.command_buffer.take();
    std::mem::swap(&mut *batch, &mut app.session.present.borrow_mut().commands);
    app.scope()
        .patch(
            id,
            Patch::Name(glory_render::Change::Set(Some("new".into()))),
        )
        .unwrap();
    let receipt = app.session.renderer.borrow_mut().apply(&batch).unwrap();
    app.session.applied.set(receipt.applied);
    drop(batch);
    assert_eq!(app.session.present.borrow().commands.len(), 1);
    app.flush().unwrap();
    assert_eq!(
        app.session
            .present
            .borrow()
            .tree
            .node(id)
            .unwrap()
            .descriptor
            .view()
            .name
            .as_deref(),
        Some("new")
    );
}

#[test]
fn failed_apply_returns_empty_storage_without_replaying_rejected_commands() {
    struct Fail;
    impl Render for Fail {
        fn capabilities(&self) -> glory_render::Capabilities {
            Default::default()
        }
        fn apply(
            &mut self,
            _: &[Mutation],
        ) -> std::result::Result<glory_render::Receipt, glory_render::ApplyError> {
            Err(glory_render::ApplyError::new(
                RenderError::Unsupported("injected"),
                glory_render::Receipt { applied: 0 },
                0,
            ))
        }
        fn request(&mut self, _: Query, _: QueryToken) -> std::result::Result<(), RenderError> {
            unreachable!()
        }
        fn drain(&mut self, _: &mut Vec<Input>) {}
    }
    let app = App::new(|_| Fail);
    app.scope()
        .create(Descriptor::new(glory_render::Props::View))
        .unwrap();
    assert_eq!(
        app.flush(),
        Err(Error::Render(RenderError::Unsupported("injected")))
    );
    assert_eq!(app.applied(), 0);
    assert_eq!(
        app.last_apply_error(),
        Some(glory_render::ApplyError::new(
            RenderError::Unsupported("injected"),
            glory_render::Receipt { applied: 0 },
            0,
        ))
    );
    assert!(app.session.present.borrow().commands.is_empty());
    assert!(app.session.command_buffer.take().is_empty());
    assert_eq!(app.flush(), Err(Error::Faulted));
}

#[test]
fn partial_apply_error_advances_session_watermark_and_records_failing_index() {
    struct Partial {
        memory: glory_render::memory::Memory,
        fail_at: usize,
    }
    impl Render for Partial {
        fn capabilities(&self) -> glory_render::Capabilities {
            Default::default()
        }
        fn apply(
            &mut self,
            mutations: &[Mutation],
        ) -> std::result::Result<glory_render::Receipt, glory_render::ApplyError> {
            let prefix = &mutations[..self.fail_at.min(mutations.len())];
            let receipt = self.memory.apply(prefix)?;
            Err(glory_render::ApplyError::new(
                RenderError::Unsupported("partial backend failure"),
                receipt,
                self.fail_at,
            ))
        }
        fn request(&mut self, _: Query, _: QueryToken) -> std::result::Result<(), RenderError> {
            unreachable!()
        }
        fn drain(&mut self, _: &mut Vec<Input>) {}
    }

    let invalid = App::new(|runtime| Partial {
        memory: glory_render::memory::Memory::new(runtime),
        fail_at: usize::MAX,
    });
    invalid
        .scope()
        .create(Descriptor::new(glory_render::Props::View))
        .unwrap();
    assert_eq!(
        invalid.flush(),
        Err(Error::Render(RenderError::InvalidResponse(
            "apply failure outside batch"
        )))
    );
    assert_eq!(invalid.applied(), 0);
    assert_eq!(invalid.last_apply_error(), None);
    assert_eq!(invalid.flush(), Err(Error::Faulted));

    let app = App::new(|runtime| Partial {
        memory: glory_render::memory::Memory::new(runtime),
        fail_at: 2,
    });
    app.scope()
        .create(Descriptor::new(glory_render::Props::View))
        .unwrap();
    app.scope()
        .create(Descriptor::new(glory_render::Props::View))
        .unwrap();
    assert_eq!(
        app.flush(),
        Err(Error::Render(RenderError::Unsupported(
            "partial backend failure"
        )))
    );
    assert_eq!(app.applied(), 2);
    assert_eq!(
        app.last_apply_error(),
        Some(glory_render::ApplyError::new(
            RenderError::Unsupported("partial backend failure"),
            glory_render::Receipt { applied: 2 },
            2,
        ))
    );
    assert_eq!(app.flush(), Err(Error::Faulted));
}

#[test]
fn batch_sync_preserves_the_first_failure_and_distinguishes_a_complete_batch() {
    use glory_render::{ApplyError, Receipt};
    let receipt = Receipt { applied: 42 };
    let first = ApplyError::new(RenderError::Unsupported("mutation"), receipt, 1);
    let sync = RenderError::Unsupported("sync");
    assert_eq!(
        ApplyError::finish(Err(first.clone()), Err(sync.clone())),
        Err(first)
    );
    let error = ApplyError::finish(Ok(receipt), Err(sync.clone())).unwrap_err();
    assert_eq!(error.failed_at, None);
    assert_eq!(error.applied, receipt);
    assert_eq!(error.error, sync);
}
