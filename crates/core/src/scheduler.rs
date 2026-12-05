//! Priority observer queues (`Structure -> Binding -> Effect`) with bounded
//! lazy tombstone compaction (`entries <= 2 * live + 64`).
use std::collections::VecDeque;

use super::{Node, RuntimeStats};
use crate::arena::{Arena, Key};

const QUEUE_SLACK: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum QueuePhase {
    Structure,
    Binding,
    Effect,
}

#[derive(Default)]
pub(super) struct Scheduler {
    structures: VecDeque<Key>,
    bindings: VecDeque<Key>,
    effects: VecDeque<Key>,
    queued: usize,
    retired: usize,
}

impl Scheduler {
    pub(super) fn push(&mut self, phase: QueuePhase, key: Key) {
        self.queued += 1;
        match phase {
            QueuePhase::Structure => self.structures.push_back(key),
            QueuePhase::Binding => self.bindings.push_back(key),
            QueuePhase::Effect => self.effects.push_back(key),
        }
    }

    pub(super) fn queued(&self) -> usize {
        self.queued
    }

    pub(super) fn entries(&self) -> usize {
        self.structures.len() + self.bindings.len() + self.effects.len()
    }

    pub(super) fn capacity(&self) -> usize {
        self.structures.capacity() + self.bindings.capacity() + self.effects.capacity()
    }

    pub(super) fn retire_one(&mut self, nodes: &Arena<Node>, stats: &mut RuntimeStats) {
        self.queued -= 1;
        // Cancel membership immediately. A small retirement must not scan
        // unrelated ready work. Only numeric stale keys wait for compaction.
        self.retired += 1;
        self.compact(nodes, stats);
    }

    pub(super) fn compact(&mut self, nodes: &Arena<Node>, stats: &mut RuntimeStats) {
        debug_assert_eq!(self.entries(), self.queued + self.retired);
        if self.retired == 0 {
            return;
        }
        let live = self.queued;
        if live == 0 {
            // Keys own no data. Clearing lengths needs no per-key destruction.
            self.structures.clear();
            self.bindings.clear();
            self.effects.clear();
        } else if self.retired > live.saturating_add(QUEUE_SLACK) {
            // Only node retirement leaves tombstones, so generation-checked
            // arena lookup is sufficient. No callback, value or graph traversal.
            stats.queue_compaction_visits += self.entries() as u64;
            self.structures.retain(|key| nodes.get(*key).is_some());
            self.bindings.retain(|key| nodes.get(*key).is_some());
            self.effects.retain(|key| nodes.get(*key).is_some());
        } else {
            return;
        }
        self.retired = 0;
        stats.queue_compactions += 1;
    }

    pub(super) fn next_observer(
        &mut self,
        nodes: &mut Arena<Node>,
        stats: &mut RuntimeStats,
    ) -> Option<Key> {
        loop {
            let key = self
                .structures
                .pop_front()
                .or_else(|| self.bindings.pop_front())
                .or_else(|| self.effects.pop_front())?;
            if let Some(node) = nodes.get_mut(key)
                && node.queued
            {
                node.queued = false;
                self.queued -= 1;
                // Draining live work can also change the live/tombstone ratio.
                // Compact before callbacks so the bound holds during reentry.
                self.compact(nodes, stats);
                return Some(key);
            }
            self.retired -= 1;
        }
    }
}
