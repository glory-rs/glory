//! Live animation membership and frame queues shared by the browser motion drivers.
use std::collections::{BTreeMap, BTreeSet};

use glory_render::NodeId;
use glory_render::memory::Memory;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Accepted<C> {
    pub(super) config: C,
    pub(super) visible: bool,
}
#[derive(Default)]
pub(super) struct MotionState<C> {
    pub supported: bool,
    pub(super) live: BTreeMap<NodeId, Accepted<C>>,
    pub(super) pending: BTreeSet<NodeId>,
    pub(super) ready: BTreeMap<NodeId, u64>,
}
pub(super) fn visible(tree: &Memory, id: NodeId) -> bool {
    let Ok(node) = tree.node(id) else {
        return false;
    };
    node.placed
        && !node.suspended
        && node
            .parent
            .is_none_or(|parent| tree.active(parent) && !tree.inert(parent))
}
impl<C: Copy + Eq> MotionState<C> {
    pub fn update(
        &mut self,
        tree: &Memory,
        changes: &crate::semantic_changes::Changes<'_>,
        config_of: impl Fn(&glory_render::Semantics) -> Option<C>,
    ) -> Vec<NodeId> {
        let mut changed = BTreeSet::new();
        for (id, semantics) in changes {
            if let Some(config) = semantics.and_then(&config_of) {
                let next = Accepted {
                    config,
                    visible: visible(tree, *id),
                };
                if self.live.get(id) != Some(&next) {
                    self.live.insert(*id, next);
                    self.pending.insert(*id);
                    self.ready.remove(id);
                    changed.insert(*id);
                }
            } else if self.live.remove(id).is_some() {
                self.pending.remove(id);
                self.ready.remove(id);
                changed.insert(*id);
            }
        }
        // Only current motion members are inspected, following their current
        // ancestor chain. There is no model/source scan or ancestry history.
        self.live.retain(|id, accepted| {
            if tree.node(*id).is_err() {
                self.pending.remove(id);
                self.ready.remove(id);
                return false;
            }
            let next = visible(tree, *id);
            if accepted.visible != next {
                accepted.visible = next;
                self.pending.insert(*id);
                changed.insert(*id);
            }
            true
        });
        changed.into_iter().collect()
    }
    pub fn retire(&mut self, id: NodeId) {
        self.live.remove(&id);
        self.pending.remove(&id);
        self.ready.remove(&id);
    }
    pub fn needs_frame(&self) -> bool {
        !self.pending.is_empty() || !self.ready.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use glory_render::*;

    use super::*;
    use crate::semantic_changes::collect;

    fn check_transitions<C: Copy + Eq + Default>(
        metadata: impl Fn(u64) -> Semantics,
        config: fn(&Semantics) -> Option<C>,
    ) {
        let mut state = MotionState::<C>::default();
        assert!(!state.supported);
        let runtime = RuntimeId::new();
        let mut ids = NodeIds::new(runtime);
        let parent = ids.allocate();
        let id = ids.allocate();
        let mut tree = Memory::new(runtime);
        let mut descriptor = Descriptor::new(Props::View);
        descriptor.semantics = Some(Box::new(metadata(0)));
        let create = [
            Mutation::Create {
                id: parent,
                node: std::rc::Rc::new(Descriptor::new(Props::View)),
            },
            Mutation::Place {
                id: parent,
                parent: None,
                before: None,
            },
            Mutation::Create {
                id,
                node: std::rc::Rc::new(descriptor),
            },
            Mutation::Place {
                id,
                parent: Some(parent),
                before: None,
            },
        ];
        tree.apply(&create).unwrap();
        assert_eq!(
            state.update(&tree, &collect(&tree, &create).metadata, config),
            [id]
        );
        assert!(state.live[&id].visible);
        assert!(state.pending.remove(&id));
        assert!(!state.needs_frame());

        for (mutation, visible) in [
            (Mutation::Suspend { id: parent }, false),
            (
                Mutation::Resume {
                    id: parent,
                    parent: None,
                    before: None,
                },
                true,
            ),
        ] {
            tree.apply(&[mutation]).unwrap();
            assert_eq!(state.update(&tree, &Default::default(), config), [id]);
            assert_eq!(state.live[&id].visible, visible);
            assert!(state.pending.remove(&id));
            assert!(state.update(&tree, &Default::default(), config).is_empty());
            assert!(!state.needs_frame());
        }

        state.ready.insert(id, 0);
        let change = [Mutation::Patch {
            id,
            patch: Patch::Semantics(Change::Set(Some(Box::new(metadata(1))))),
        }];
        tree.apply(&change).unwrap();
        assert_eq!(
            state.update(&tree, &collect(&tree, &change).metadata, config),
            [id]
        );
        assert!(!state.ready.contains_key(&id));
        assert!(state.pending.contains(&id));

        state.ready.insert(id, 1);
        state.retire(id);
        assert!(!state.live.contains_key(&id));
        assert!(!state.needs_frame());

        // Re-admit the current declaration, then retire the whole subtree.
        state.update(&tree, &collect(&tree, &change).metadata, config);
        assert!(state.pending.contains(&id));
        state.ready.insert(id, 1);
        tree.apply(&[Mutation::Dispose { id: parent }]).unwrap();
        state.update(&tree, &Default::default(), config);
        assert!(!state.live.contains_key(&id));
        assert!(!state.needs_frame());
    }
    #[test]
    fn presence_membership_transitions() {
        let metadata = |revision| Semantics {
            hidden: revision != 0,
            inert: revision != 0,
            presence: Some(Box::new(PresenceConfig {
                revision,
                open: revision == 0,
                ..Default::default()
            })),
            ..Default::default()
        };
        check_transitions(metadata, |s| s.presence.as_deref().copied());
    }
    #[test]
    fn collapse_membership_transitions() {
        let metadata = |revision| Semantics {
            hidden: revision != 0,
            inert: revision != 0,
            collapse: Some(CollapseConfig {
                revision,
                open: revision == 0,
                ..Default::default()
            }),
            ..Default::default()
        };
        check_transitions(metadata, |s| s.collapse);
    }
}
