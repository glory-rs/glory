//! Bounded editor projections over an application-owned structured document.
//! Objects never enter a browser's editable subtree or its text serialization.
use std::ops::Range;
use std::sync::Arc;

use crate::{
    Error, MAX_RICH_BLOCKS, MAX_RICH_METADATA_BYTES, MAX_RICH_RUNS, MAX_RICH_TEXT_BYTES, RichBlock,
    RichDocument, RichFormat, RichMarks, RichSelection, RichSnapshot,
};

/// Interleave text with application widgets. A table can own independent flows
/// per cell. An image, page break or other object does not need to be Clone.
#[derive(Debug, PartialEq, Eq)]
pub enum RichPart<T> {
    Text(RichBlock),
    Object(T),
}

/// A contiguous editable range. Offsets are UTF-16 within each block. Block
/// indices in the source include objects, indices in the editor start at zero.
#[derive(Clone, Debug)]
pub struct RichWindow {
    start: usize,
    document: Arc<RichDocument>,
}

impl RichWindow {
    /// Read only consecutive text from the requested position. None means
    /// end of source or an object: render that object separately. Pass a
    /// subslice ending at a layout boundary to stop earlier.
    pub fn at<T>(source: &[RichPart<T>], start: usize) -> Result<Option<Self>, Error> {
        let tail = source
            .get(start..)
            .ok_or(Error::InvalidProps("rich window outside source"))?;
        Self::project(
            start,
            tail.iter().map_while(|part| match part {
                RichPart::Text(block) => Some(block),
                RichPart::Object(_) => None,
            }),
        )
    }

    /// Project directly from a custom indexed model. The iterator starts at
    /// source index start. Probes at most MAX_RICH_BLOCKS / 2 entries. A normal
    /// window leaves half the input budget for edits, but a single larger
    /// valid paragraph is accepted intact. Never split or truncate a run.
    pub fn project<'a>(
        start: usize,
        blocks: impl IntoIterator<Item = &'a RichBlock>,
    ) -> Result<Option<Self>, Error> {
        let mut window = Vec::new();
        let mut runs = 0;
        let mut bytes = 0usize;
        let mut metadata = 0usize;
        for block in blocks.into_iter().take(MAX_RICH_BLOCKS / 2) {
            if block.runs.len() > MAX_RICH_RUNS {
                return Err(Error::InvalidProps("oversize rich window block"));
            }
            runs += block.runs.len();
            for run in &block.runs {
                bytes = bytes.saturating_add(run.text.len());
                metadata = metadata.saturating_add(run.marks.link.as_ref().map_or(0, String::len));
            }
            if !window.is_empty()
                && (runs > MAX_RICH_RUNS / 2
                    || bytes > MAX_RICH_TEXT_BYTES / 2
                    || metadata > MAX_RICH_METADATA_BYTES / 2)
            {
                break;
            }
            if bytes > MAX_RICH_TEXT_BYTES || metadata > MAX_RICH_METADATA_BYTES {
                return Err(Error::InvalidProps("oversize rich window block"));
            }
            window.push(block.clone());
        }
        if window.is_empty() {
            return Ok(None);
        }
        Self::new(start, Arc::new(RichDocument { blocks: window })).map(Some)
    }

    /// Use an existing canonical document without copying its blocks.
    pub fn new(start: usize, document: Arc<RichDocument>) -> Result<Self, Error> {
        document.validate()?;
        start
            .checked_add(document.blocks.len())
            .ok_or(Error::InvalidProps("rich window index overflow"))?;
        Ok(Self { start, document })
    }
    pub fn range(&self) -> Range<usize> {
        self.start..self.start + self.document.blocks.len()
    }
    pub fn document(&self) -> &Arc<RichDocument> {
        &self.document
    }

    pub fn to_source(&self, mut local: RichSelection) -> Result<RichSelection, Error> {
        self.document.validate_selection(local)?;
        local.anchor.block += self.start;
        local.focus.block += self.start;
        Ok(local)
    }
    pub fn to_local(&self, mut source: RichSelection) -> Result<RichSelection, Error> {
        for point in [&mut source.anchor, &mut source.focus] {
            point.block = point
                .block
                .checked_sub(self.start)
                .ok_or(Error::InvalidProps("selection before rich window"))?;
        }
        self.document.validate_selection(source)?;
        Ok(source)
    }

    /// Format a source selection without reading or rewriting other windows.
    pub fn format(
        &self,
        selection: RichSelection,
        format: RichFormat,
    ) -> Result<Option<RichWindowEdit>, Error> {
        let local = self.to_local(selection)?;
        let doc = self.document.format(local, format)?;
        self.diff(Arc::new(doc), local)
    }

    /// Replace text in source coordinates. Refuse selections crossing the
    /// window boundary, including embedded objects, without changing the source.
    pub fn replace(
        &self,
        selection: RichSelection,
        text: &str,
        marks: RichMarks,
    ) -> Result<Option<RichWindowEdit>, Error> {
        let (doc, caret) = self
            .document
            .replace(self.to_local(selection)?, text, marks)?;
        self.diff(Arc::new(doc), caret)
    }

    /// Produce a source edit only on committed input. The caller must first
    /// check the snapshot's node revision. Composition remains host-local.
    pub fn edit(&self, snapshot: &RichSnapshot) -> Result<Option<RichWindowEdit>, Error> {
        if snapshot.composing {
            snapshot.validate()?;
            return Ok(None);
        }
        self.diff(snapshot.document.clone(), snapshot.selection)
    }

    fn diff(
        &self,
        document: Arc<RichDocument>,
        local: RichSelection,
    ) -> Result<Option<RichWindowEdit>, Error> {
        let after = Self::new(self.start, document)?;
        let selection = after.to_source(local)?;
        if self.document == after.document {
            return Ok(None);
        }
        let old = &self.document.blocks;
        let new = &after.document.blocks;
        let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
        let tail = old[head..]
            .iter()
            .rev()
            .zip(new[head..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        Ok(Some(RichWindowEdit {
            before: self.clone(),
            after,
            head,
            tail,
            selection,
        }))
    }
}

/// One contiguous block splice. Only two bounded snapshots are retained,
/// including for undo. No objects or off-screen text are cloned.
#[derive(Debug, Clone)]
pub struct RichWindowEdit {
    before: RichWindow,
    after: RichWindow,
    head: usize,
    tail: usize,
    selection: RichSelection,
}
impl RichWindowEdit {
    pub fn before(&self) -> &RichWindow {
        &self.before
    }
    pub fn after(&self) -> &RichWindow {
        &self.after
    }
    /// Absolute block indices in the old source.
    pub fn removed(&self) -> Range<usize> {
        self.before.start + self.head..self.before.range().end - self.tail
    }
    pub fn inserted(&self) -> &[RichBlock] {
        let blocks = &self.after.document.blocks;
        &blocks[self.head..blocks.len() - self.tail]
    }
    /// Unchanged UTF-16 units at the start and end of the changed blocks.
    /// Includes marks in the comparison. A host can keep additional run metadata
    /// on those edges. Whole unchanged blocks are already outside the splice.
    /// Returns zero on a missing edge or a change of block kind.
    pub fn unchanged_edges(&self) -> (usize, usize) {
        fn units(block: &RichBlock) -> impl DoubleEndedIterator<Item = (char, &RichMarks)> {
            block
                .runs
                .iter()
                .flat_map(|run| run.text.chars().map(|c| (c, &run.marks)))
        }
        let old =
            &self.before.document.blocks[self.head..self.before.document.blocks.len() - self.tail];
        let new = self.inserted();
        let ([first, ..], [next, ..]) = (old, new) else {
            return (0, 0);
        };
        let prefix = if first.kind == next.kind {
            units(first)
                .zip(units(next))
                .take_while(|(a, b)| a == b)
                .map(|((c, _), _)| c.len_utf16())
                .sum()
        } else {
            0
        };
        let last = &old[old.len() - 1];
        let end = &new[new.len() - 1];
        if last.kind != end.kind {
            return (prefix, 0);
        }
        let limit = (last.utf16_len() - if old.len() == 1 { prefix } else { 0 })
            .min(end.utf16_len() - if new.len() == 1 { prefix } else { 0 });
        let mut suffix = 0;
        for (a, b) in units(last).rev().zip(units(end).rev()) {
            if a != b || suffix + a.0.len_utf16() > limit {
                break;
            }
            suffix += a.0.len_utf16();
        }
        (prefix, suffix)
    }
    /// Absolute selection in the updated source, retaining direction.
    pub fn selection(&self) -> RichSelection {
        self.selection
    }

    /// Check the full local preimage before writing. The host must also
    /// invalidate windows on external reorders or document switches: text
    /// equality alone cannot identify two equal paragraphs.
    pub fn apply<T>(&self, parts: &mut Vec<RichPart<T>>) -> Result<(), Error> {
        self.splice(parts, &self.before, &self.after)
    }
    pub fn undo<T>(&self, parts: &mut Vec<RichPart<T>>) -> Result<(), Error> {
        self.splice(parts, &self.after, &self.before)
    }
    fn splice<T>(
        &self,
        parts: &mut Vec<RichPart<T>>,
        from: &RichWindow,
        to: &RichWindow,
    ) -> Result<(), Error> {
        let current = parts
            .get(from.range())
            .ok_or(Error::InvalidProps("missing rich window"))?;
        if !current
            .iter()
            .zip(&from.document.blocks)
            .all(|(part, block)| matches!(part, RichPart::Text(text) if text == block))
        {
            return Err(Error::InvalidProps("stale rich window"));
        }
        let blocks = &to.document.blocks;
        let insert = &blocks[self.head..blocks.len() - self.tail];
        let range = from.start + self.head..from.range().end - self.tail;
        parts.splice(range, insert.iter().cloned().map(RichPart::Text));
        Ok(())
    }
}
