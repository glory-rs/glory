use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::rc::Rc;

use glory_html::display::{Frame, Placement, Queue, Value as SlotValue};
use glory_html::{Edit, Kind, Mapper, Op, Property, Shape, Sink};
use glory_render::{Error, NodeId};
use serde_json::{Value, json};

// Declaration identities are request-local wire keys, never pointer/Runtime IDs.
// Keep only declarations referenced by live (including suspended) instances.
struct Declaration {
    key: u64,
    references: usize,
    sent: bool,
}

// Reserve the final byte for the shell closing bracket or the edit separator.
// Reject a large write before it can grow the destination buffer.
struct LimitedJson<'a> {
    bytes: &'a mut Vec<u8>,
    limit: usize,
}

impl std::io::Write for LimitedJson<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if buf.len() >= self.limit.saturating_sub(self.bytes.len()) {
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(crate) struct Edits {
    keys: HashMap<NodeId, u64>,
    encoded: Vec<u8>,
    pub recording: bool,
    limit: usize,
    queue: Rc<Queue>,
    frames: HashMap<NodeId, Rc<Frame>>,
    owners: HashMap<*const Frame, NodeId>,
    declarations: HashMap<usize, Declaration>,
}
impl Edits {
    pub fn new(limit: usize) -> Self {
        Self {
            keys: HashMap::new(),
            encoded: Vec::new(),
            recording: false,
            limit,
            queue: Rc::default(),
            frames: HashMap::new(),
            owners: HashMap::new(),
            declarations: HashMap::new(),
        }
    }
    pub fn take(&mut self) -> String {
        String::from_utf8(std::mem::take(&mut self.encoded)).expect("JSON is UTF-8")
    }
    pub fn clear(&mut self) {
        self.frames.clear();
        self.owners.clear();
        self.declarations.clear();
        self.queue.take();
        self.keys = HashMap::new();
        self.encoded = Vec::new();
    }
    #[cfg(test)]
    pub(super) fn display_stats(&self) -> (usize, usize) {
        (self.frames.len(), self.declarations.len())
    }
    fn key(&self, id: NodeId) -> Result<u64, Error> {
        self.keys.get(&id).copied().ok_or(Error::NodeGone(id))
    }
    fn register(&mut self, id: NodeId, key: u64, shape: &Shape) {
        if let Some(Placement::Root(frame)) = &shape.display {
            self.declarations
                .entry(frame.compiled() as *const _ as usize)
                .or_insert(Declaration {
                    key,
                    references: 0,
                    sent: false,
                })
                .references += 1;
            self.owners.insert(Rc::as_ptr(frame), id);
            self.frames.insert(id, frame.clone());
            frame.bind(&self.queue, id);
        }
    }
    fn shape(&mut self, node: &Shape, initial_wire: Option<bool>) -> Result<Value, Error> {
        let mut value = shape(node);
        if let Some(placement) = &node.display {
            value["display"] = match placement {
                Placement::Root(frame) => {
                    let declaration = self
                        .declarations
                        .get_mut(&(frame.compiled() as *const _ as usize))
                        .ok_or(Error::InvalidProps("unregistered stream template"))?;
                    let send_wire = initial_wire.unwrap_or(!declaration.sent);
                    let wire = send_wire.then(|| frame.compiled().wire.as_str());
                    declaration.sent |= send_wire;
                    let values = (0..frame.compiled().slots.len())
                        .map(|slot| frame.value(slot as u16).map(slot_value))
                        .collect::<Result<Vec<_>, _>>()?;
                    json!({"kind":"root","declaration":declaration.key.to_string(),"wire":wire,"values":values})
                }
                Placement::Outlet { frame, slot } => {
                    json!({"kind":"outlet","owner":self.key(*self.owners.get(&Rc::as_ptr(frame)).ok_or(Error::InvalidPlacement("missing stream template owner"))?)?.to_string(),"slot":slot})
                }
            };
        }
        Ok(value)
    }

    pub fn initial(&mut self, model: &Mapper) -> Result<(String, String), super::Error> {
        let mut ids: Vec<_> = self.keys.iter().map(|(&id, &key)| (key, id)).collect();
        ids.sort_unstable_by_key(|&(key, _)| key);
        // The first live key carries the declaration on the wire, even when DOM
        // order visits a later instance first or the first instance is detached.
        let mut first = HashMap::new();
        for &(key, id) in &ids {
            if let Some(frame) = self.frames.get(&id) {
                first.entry(frame.compiled() as *const _).or_insert(key);
            }
        }
        let limit = self.limit;
        let mut encode =
            |id, key, shape: &Shape, bytes: &mut Vec<u8>| -> Result<Range<usize>, super::Error> {
                let node = model.tree().node(id)?;
                let key_of = |id| model.key(id).expect("live node key").to_string();
                let initial_wire = match &shape.display {
                    Some(Placement::Root(frame)) => {
                        Some(first.get(&(frame.compiled() as *const _)) == Some(&key))
                    }
                    _ => None,
                };
                let value = json!({
                    "key": key.to_string(),
                    "shape": self.shape(shape, initial_wire)?,
                    "parent": node.parent.map(key_of),
                    "children": node.children.iter().copied().map(key_of).collect::<Vec<_>>(),
                    "placed": node.placed,
                    "suspended": node.suspended,
                });
                if bytes.len() > 1 {
                    bytes.push(b',');
                }
                let start = bytes.len();
                if let Err(error) = serde_json::to_writer(LimitedJson { bytes, limit }, &value) {
                    if error.is_io() {
                        return Err(super::Error::Limit("shell bytes"));
                    }
                    return Err(error.into());
                }
                Ok(start..bytes.len())
            };
        let mut bytes = vec![b'['];
        let mut spans = BTreeMap::new();
        let html = glory_html::serialize_with_shapes(
            model.tree(),
            |id| model.key(id),
            |id, key, shape| {
                spans.insert(key, encode(id, key, shape, &mut bytes)?);
                Ok::<_, super::Error>(())
            },
        )?;
        for (key, id) in ids {
            if let std::collections::btree_map::Entry::Vacant(entry) = spans.entry(key) {
                let shape = glory_html::shape_in(model.tree(), id)?;
                entry.insert(encode(id, key, &shape, &mut bytes)?);
            }
        }
        // Reorder encoded records only when physical traversal differed from
        // wire key order. At most one node's JSON tree is retained at a time.
        if !spans.values().map(|span| span.start).is_sorted() {
            let mut ordered = Vec::with_capacity(bytes.len() + 1);
            ordered.push(b'[');
            for span in spans.into_values() {
                if ordered.len() > 1 {
                    ordered.push(b',');
                }
                ordered.extend_from_slice(&bytes[span]);
            }
            bytes = ordered;
        }
        bytes.push(b']');
        Ok((html, String::from_utf8(bytes).expect("JSON is UTF-8")))
    }
    fn push(&mut self, value: Value) -> Result<(), Error> {
        let start = self.encoded.len();
        if start != 0 {
            self.encoded.push(b',');
        }
        let output = LimitedJson {
            bytes: &mut self.encoded,
            limit: self.limit,
        };
        if let Err(error) = serde_json::to_writer(output, &value) {
            self.encoded.truncate(start);
            return Err(if error.is_io() {
                Error::InvalidProps("stream edit chunk byte limit")
            } else {
                Error::Backend(error.to_string())
            });
        }
        Ok(())
    }
    pub fn flush_display(&mut self) -> Result<(), Error> {
        for id in self.queue.take() {
            let Some(frame) = self.frames.get(&id) else {
                continue;
            };
            let changes = frame.take_changes();
            if self.recording && !changes.is_empty() {
                let values: Vec<_> = changes
                    .into_iter()
                    .map(|(slot, value)| json!([slot, slot_value(value)]))
                    .collect();
                self.push(json!({"op":"display","key":self.key(id)?.to_string(),"values":values}))?;
            }
        }
        Ok(())
    }
}
fn slot_value(value: SlotValue) -> Value {
    match value {
        SlotValue::Text(text) => json!(text),
        SlotValue::Flag(flag) => json!(flag),
        SlotValue::None => Value::Null,
    }
}
fn property(value: &Property) -> Value {
    match value {
        Property::Text(value) => json!(value),
        Property::Bool(value) => json!(value),
        Property::SelectedKeys(keys) => json!(keys),
        Property::RichDocument(document) => json!(document.blocks.iter().map(|block| {
            let kind=match block.kind {glory_render::RichBlockKind::Paragraph=>0,glory_render::RichBlockKind::Quote=>7,glory_render::RichBlockKind::Heading(level)=>level};
            json!({"kind":kind,"runs":block.runs.iter().map(|run|json!({"text":run.text,"bold":run.marks.bold,"italic":run.marks.italic,"code":run.marks.code,"link":run.marks.link})).collect::<Vec<_>>()})
        }).collect::<Vec<_>>()),
    }
}
pub(super) fn shape(shape: &Shape) -> Value {
    fn option(value: &glory_render::SelectOption) -> Value {
        json!({"key":value.key.as_str(),"label":value.label,"value":value.value,"disabled":value.disabled})
    }
    let options = shape.select_options.as_ref().map(|config| {
        let entries: Vec<_> = config.entries.iter().map(|entry| match entry {
            glory_render::SelectEntry::Divider => json!({"divider":true}),
                glory_render::SelectEntry::Option(value) => option(value),
            glory_render::SelectEntry::Group(group) => json!({"label":group.label,"disabled":group.disabled,"options":group.options.iter().map(option).collect::<Vec<_>>()})
        }).collect();
        json!({"entries":entries,"placeholder":config.placeholder})
    });
    let pieces: Vec<_> = shape
        .pieces
        .iter()
        .map(|piece| {
            let mut value = match &piece.kind {
                Kind::Text(text) => json!({"text":text}),
                Kind::Element {
                    tag,
                    attributes,
                    properties,
                } => {
                    let properties: serde_json::Map<_, _> = properties
                        .iter()
                        .map(|(&name, value)| (name.into(), property(value)))
                        .collect();
                    json!({"tag":tag,"attributes":attributes,"properties":properties})
                }
            };
            value["part"] = json!(piece.part.name());
            value["parent"] = json!(piece.parent.map(|part| part.name()));
            value
        })
        .collect();
    json!({"pieces":pieces,"options":options,"children":shape.children.map(|part|part.name()),"control":shape.control.map(|part|part.name()),"revision":shape.revision})
}
impl Sink for Edits {
    fn apply(&mut self, op: Op) -> Result<(), Error> {
        let value = match op {
            Op::Create {
                id,
                key,
                shape: node,
            } => {
                self.keys.insert(id, key);
                self.register(id, key, &node);
                if self.recording {
                    Some(
                        json!({"op":"create","key":key.to_string(),"shape":self.shape(&node, None)?}),
                    )
                } else {
                    None
                }
            }
            Op::Patch { id, edits } => {
                if !self.recording {
                    return Ok(());
                }
                let edits: Vec<_> = edits
                    .into_iter()
                    .map(|edit| match edit {
                        Edit::Revision(revision) => json!({"edit":"revision","value":revision}),
                        Edit::Text { part, value } => json!({"edit":"text","part":part.name(),"value":value}),
                        Edit::Attribute { part, name, value } => json!({"edit":"attribute","part":part.name(),"name":name,"value":value}),
                        Edit::Property { part, name, value } => json!({"edit":"property","part":part.name(),"name":name,"value":property(&value)}),
                    })
                    .collect();
                (!edits.is_empty())
                    .then(|| {
                        self.key(id)
                            .map(|key| json!({"op":"patch","key":key.to_string(),"edits":edits}))
                    })
                    .transpose()?
            }
            Op::Place { id, parent, before } => {
                if !self.recording {
                    return Ok(());
                }
                Some(
                    json!({"op":"place","key":self.key(id)?.to_string(),"parent":parent.map(|id|self.key(id).map(|key|key.to_string())).transpose()?,"before":before.map(|id|self.key(id).map(|key|key.to_string())).transpose()?}),
                )
            }
            Op::Suspend { id } => self
                .recording
                .then(|| {
                    self.key(id)
                        .map(|key| json!({"op":"suspend","key":key.to_string()}))
                })
                .transpose()?,
            Op::Dispose { id, subtree } => {
                let key = self.key(id)?;
                let removed: Vec<_> = subtree
                    .into_iter()
                    .filter_map(|id| {
                        if let Some(frame) = self.frames.remove(&id) {
                            self.owners.remove(&Rc::as_ptr(&frame));
                            let address = frame.compiled() as *const _ as usize;
                            let declaration = self
                                .declarations
                                .get_mut(&address)
                                .expect("live declaration");
                            declaration.references -= 1;
                            if declaration.references == 0 {
                                self.declarations.remove(&address);
                            }
                        }
                        self.keys.remove(&id)
                    })
                    .map(|key| key.to_string())
                    .collect();
                self.recording
                    .then(|| json!({"op":"dispose","key":key.to_string(),"subtree":removed}))
            }
        };
        if let Some(value) = value {
            self.push(value)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod budget_tests {
    use super::*;

    #[test]
    fn oversize_writes_preserve_the_prefix_without_buffering_the_rejected_string() {
        let mut edits = Edits::new(8);
        edits.push(json!(12)).unwrap();
        let rejected = Error::InvalidProps("stream edit chunk byte limit");
        assert_eq!(
            edits.push(json!("x".repeat(1_000_000))),
            Err(rejected.clone())
        );
        assert!(edits.encoded.capacity() < 1024);
        // Exactly seven payload bytes leave room for the charged separator.
        edits.push(json!("ab")).unwrap();
        assert_eq!(edits.push(json!(0)), Err(rejected));
        assert_eq!(edits.take(), r#"12,"ab""#);
    }

    #[test]
    fn counts_escaped_bytes_and_rejects_an_exactly_full_payload() {
        let value = json!("\n");
        let mut edits = Edits::new(4);
        assert!(edits.push(value.clone()).is_err());
        assert!(edits.take().is_empty());
        let mut edits = Edits::new(5);
        edits.push(value.clone()).unwrap();
        assert_eq!(edits.take(), value.to_string());
    }
}
