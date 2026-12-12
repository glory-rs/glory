//! One bounded Plan host segment. Unsupported/input operations flush before
//! falling back. The mapper confirms exactly the JS-completed semantic prefix.
use glory_html::{Mapper, PreparedOp};
use glory_render::Mutation;

use super::*;

const NONE: u32 = u32::MAX;
const MAX_RECORDS: usize = 4096;
const MAX_BYTES: usize = 64 * 1024;

enum Confirm {
    Create(usize),
    Place(Rc<Entry>, Option<NodeId>),
    Dispose(NodeId, Vec<NodeId>, Rc<plans::Instance>),
    Fields,
}
struct Target {
    entry: Rc<Entry>,
    created: bool,
}
impl std::ops::Deref for Target {
    type Target = Entry;
    fn deref(&self) -> &Entry {
        &self.entry
    }
}
struct Packet {
    objects: Vec<JsValue>,
    records: Vec<u32>,
    strings: String,
    units: u32,
    bank: Option<js_sys::Array>,
    parts: u32,
    entries: HashMap<NodeId, usize>,
    created: Vec<(NodeId, Rc<Entry>)>,
    confirms: Vec<Confirm>,
    bank_object: Option<u32>,
    prototype_object: Option<(Rc<plans::Prototype>, u32)>,
    destination: Option<(Option<NodeId>, (u32, u32, u32))>,
}
impl Packet {
    fn new() -> Self {
        Self {
            objects: Vec::new(),
            records: Vec::new(),
            strings: String::new(),
            units: 0,
            bank: None,
            parts: 0,
            entries: HashMap::new(),
            created: Vec::new(),
            confirms: Vec::new(),
            bank_object: None,
            prototype_object: None,
            destination: None,
        }
    }
    fn object(&mut self, value: &JsValue) -> u32 {
        let index = self.objects.len() as u32;
        self.objects.push(value.clone());
        index
    }
    fn string(&mut self, value: &str) -> (u32, u32) {
        let start = self.units;
        self.strings.push_str(value);
        self.units += value.encode_utf16().count() as u32;
        (start, self.units)
    }
    fn record(&mut self, record: [u32; 10]) {
        self.records.extend(record);
    }
    fn entry(&self, dom: &Dom, id: NodeId) -> Result<Target, Error> {
        self.entries
            .get(&id)
            .map(|index| Target {
                entry: self.created[*index].1.clone(),
                created: true,
            })
            .map(Ok)
            .unwrap_or_else(|| {
                dom.entry(id).map(|entry| Target {
                    entry,
                    created: false,
                })
            })
    }
    fn target(&mut self, entry: &Target, part: Part) -> Result<(u32, u32), Error> {
        if let Some((instance, member)) = &entry.parts.planned {
            let address = instance
                .address(*member, part)
                .ok_or(Error::Unsupported("HTML part"))?;
            let object = if entry.created {
                if let Some(object) = self.bank_object {
                    object
                } else {
                    let object = self.object(&instance.values);
                    self.bank_object = Some(object);
                    object
                }
            } else {
                self.object(&instance.values)
            };
            Ok((object, address))
        } else {
            Ok((self.object(entry.node(part)?.as_ref()), NONE))
        }
    }
    fn destination(&mut self, dom: &Dom, parent: Option<NodeId>) -> Result<(u32, u32, u32), Error> {
        if let Some((cached, destination)) = self.destination
            && cached == parent
        {
            return Ok(destination);
        }
        let destination = if let Some(parent) = parent {
            let entry = self.entry(dom, parent)?;
            if let Some(part) = entry.children {
                let (object, address) = self.target(&entry, part)?;
                (object, address, 0)
            } else if entry.parts.is_empty() {
                (self.object(entry.last().as_ref()), NONE, 1)
            } else {
                return Err(Error::InvalidProps("node has no HTML child slot"));
            }
        } else if let Some(end) = dom.root_end.borrow().as_ref() {
            (self.object(end.as_ref()), NONE, 1)
        } else {
            (self.object(dom.root.as_ref()), NONE, 0)
        };
        self.destination = Some((parent, destination));
        Ok(destination)
    }
    fn encode(&mut self, dom: &Dom, op: PreparedOp) -> Result<bool, Error> {
        match op {
            PreparedOp::Plan {
                plan,
                ids,
                keys,
                shape,
            } => {
                shape.validate_instance(&plan, &ids, &keys)?;
                let Some(prototype) = dom.plans.submission(
                    &dom.document,
                    &plan,
                    &shape,
                    !self.confirms.is_empty(),
                )?
                else {
                    return Ok(false);
                };
                // Canonical decimal identities are ASCII. Append directly to
                // this segment's bounded string area, without a row-local String.
                let first_byte = self.strings.len();
                let start = self.units;
                use std::fmt::Write;
                for (index, id) in ids.iter().enumerate() {
                    if index != 0 {
                        self.strings.push('\0');
                    }
                    write!(
                        &mut self.strings,
                        "{}.{}.{}",
                        id.runtime().value(),
                        id.slot(),
                        id.generation()
                    )
                    .expect("identity string");
                }
                if self.strings.len() > MAX_BYTES {
                    self.strings.truncate(first_byte);
                    return Ok(false);
                }
                self.units += (self.strings.len() - first_byte) as u32;
                let end = self.units;
                let offset = self.parts;
                let instance = plans::Instance::pooled(
                    prototype.clone(),
                    self.bank.get_or_insert_with(js_sys::Array::new).clone(),
                    offset,
                    ids.len(),
                );
                let first = self.created.len();
                for (index, node_shape) in shape.shapes.iter().enumerate() {
                    let parts = Parts::planned(instance.clone(), index);
                    let entry = Entry::new(
                        node_shape,
                        parts,
                        Boundary::Part(node_shape.root_part()?),
                        None,
                        None,
                        false,
                    );
                    entry.parent.set(shape.parents[index].map(|p| ids[p]));
                    self.entries.insert(ids[index], self.created.len());
                    self.created.push((ids[index], entry));
                }
                self.parts += prototype.parts();
                let object = if let Some((cached, object)) = &self.prototype_object
                    && Rc::ptr_eq(cached, &prototype)
                {
                    *object
                } else {
                    let object = self.object(&prototype.host);
                    self.prototype_object = Some((prototype, object));
                    object
                };
                self.record([1, object, offset, 0, 0, 0, 0, 0, start, end]);
                self.confirms
                    .push(Confirm::Create(self.created.len() - first));
            }
            PreparedOp::Op(Op::Patch { id, edits }) => {
                let entry = self.entry(dom, id)?;
                if entry.parts.planned.is_none()
                    || edits
                        .iter()
                        .any(|edit| !matches!(edit, Edit::Text { .. } | Edit::Attribute { .. }))
                {
                    return Ok(false);
                }
                let bytes: usize = edits
                    .iter()
                    .map(|edit| match edit {
                        Edit::Text { value, .. } => value.len(),
                        Edit::Attribute { name, value, .. } => {
                            name.len() + value.as_ref().map_or(0, String::len)
                        }
                        _ => 0,
                    })
                    .sum();
                if self.strings.len() + bytes > MAX_BYTES {
                    return Ok(false);
                }
                for edit in edits {
                    match edit {
                        Edit::Text { part, value } => {
                            let (object, address) = self.target(&entry, part)?;
                            let (start, end) = self.string(&value);
                            self.record([2, object, address, 0, 0, 0, 0, 0, start, end]);
                        }
                        Edit::Attribute { part, name, value } => {
                            let (object, address) = self.target(&entry, part)?;
                            let (start, name_end) = self.string(name);
                            let kind = if value.is_some() { 3 } else { 4 };
                            let (_, end) = self.string(value.as_deref().unwrap_or_default());
                            self.record([kind, object, address, 0, 0, 0, 0, start, name_end, end]);
                        }
                        _ => unreachable!(),
                    }
                }
                self.confirms.push(Confirm::Fields);
            }
            PreparedOp::Op(Op::Place { id, parent, before }) => {
                let entry = self.entry(dom, id)?;
                let Boundary::Part(part) = entry.boundary else {
                    return Ok(false);
                };
                if entry.parts.planned.is_none() {
                    return Ok(false);
                }
                let (object, address) = self.target(&entry, part)?;
                let (dest, dest_address, range) = self.destination(dom, parent)?;
                let (before, before_address) = if let Some(before) = before {
                    let entry = self.entry(dom, before)?;
                    match entry.boundary {
                        Boundary::Part(part) => self.target(&entry, part)?,
                        Boundary::Range(..) => (self.object(entry.first().as_ref()), NONE),
                    }
                } else {
                    (NONE, NONE)
                };
                self.record([
                    5,
                    object,
                    address,
                    dest,
                    dest_address,
                    before,
                    before_address,
                    range,
                    0,
                    0,
                ]);
                self.confirms.push(Confirm::Place(entry.entry, parent));
            }
            PreparedOp::Op(Op::Dispose { id, subtree }) => {
                let entry = self.entry(dom, id)?;
                let Some((instance, 0)) = &entry.parts.planned else {
                    return Ok(false);
                };
                let Boundary::Part(part) = entry.boundary else {
                    return Ok(false);
                };
                // Full original instances only. Partial/moved members and foreign
                // descendants retain the existing retirement implementation.
                if subtree.len() != instance.members()
                    || subtree.iter().any(|id| {
                        self.entry(dom, *id).map_or(true, |e| {
                            e.edit != EditKind::None
                                || e.interests.borrow().contains(&EventKind::Resize)
                                || e.parts
                                    .planned
                                    .as_ref()
                                    .is_none_or(|(other, _)| !Rc::ptr_eq(instance, other))
                        })
                    })
                {
                    return Ok(false);
                }
                let (object, address) = self.target(&entry, part)?;
                self.record([
                    6,
                    object,
                    address,
                    instance.offset,
                    instance.offset + instance.prototype.parts(),
                    0,
                    0,
                    0,
                    0,
                    0,
                ]);
                self.confirms
                    .push(Confirm::Dispose(id, subtree, instance.clone()));
            }
            _ => return Ok(false),
        }
        self.record([0; 10]);
        Ok(true)
    }
    fn confirm(&mut self, dom: &Dom, accepted: usize) -> Result<(), Error> {
        let mut created = self.created.drain(..);
        for confirm in self.confirms.drain(..).take(accepted) {
            match confirm {
                Confirm::Create(count) => {
                    let mut table = dom.entries.borrow_mut();
                    for (id, entry) in created.by_ref().take(count) {
                        table.insert(id, entry);
                    }
                }
                Confirm::Place(entry, parent) => entry.parent.set(parent),
                Confirm::Dispose(id, subtree, instance) => {
                    instance.cleared.set(true);
                    dom.dispose_confirmed(id, subtree, true)?;
                }
                Confirm::Fields => {}
            }
        }
        Ok(())
    }
}

/// Ordered fallback is handled by the caller. Returning zero requests exactly
/// one scalar mutation before trying another segment.
pub(in crate::browser) fn apply(
    dom: &Dom,
    mapper: &mut Mapper,
    mutations: &[Mutation],
) -> Result<usize, (usize, Error)> {
    if dom.staging.get() {
        return Ok(0);
    }
    let Ok(mut prepared) = mapper.submission() else {
        return Ok(0);
    };
    if !mutations.first().is_some_and(|m| prepared.supports(m)) {
        return Ok(0);
    }
    let mut packet = Packet::new();
    let mut pending_error = None;
    for mutation in mutations {
        if !prepared.supports(mutation) || packet.records.len() / 10 + 16 > MAX_RECORDS {
            break;
        }
        // Ordinary nodes use the scalar sink. Avoid preparing and rolling back
        // their style patch just to discover they have no Plan address.
        if let Mutation::Patch {
            id,
            patch: glory_render::Patch::Style(_) | glory_render::Patch::StyleProp(_),
        } = mutation
            && packet
                .entry(dom, *id)
                .is_ok_and(|target| target.parts.planned.is_none())
        {
            break;
        }
        let op = match prepared.prepare(mutation) {
            Ok(op) => op,
            Err(Error::Unsupported(_)) => break,
            Err(error) => {
                pending_error = Some(error);
                break;
            }
        };
        match packet.encode(dom, op) {
            Ok(true) => {}
            Ok(false) | Err(Error::Unsupported(_)) => {
                prepared.discard_last();
                break;
            }
            Err(error) => {
                prepared.discard_last();
                pending_error = Some(error);
                break;
            }
        }
    }
    if prepared.is_empty() {
        return pending_error.map_or(Ok(0), |error| Err((0, error)));
    }
    let reply = plans::submit_plans(
        &packet.objects,
        &packet.records,
        &packet.strings,
        packet.bank.as_ref(),
        dom.live.get(),
    )
    .map_err(|value| (0, backend(value)))?;
    let accepted = reply
        .get(0)
        .as_f64()
        .ok_or((0, Error::InvalidProps("submission prefix")))? as usize;
    let status = reply
        .get(1)
        .as_f64()
        .ok_or((0, Error::InvalidProps("submission status")))? as u32;
    if accepted > prepared.len() || status > 2 || (status == 0 && accepted != prepared.len()) {
        return Err((0, Error::InvalidProps("invalid submission completion")));
    }
    let host_error = (status == 2).then(|| {
        Error::Backend(
            reply
                .get(2)
                .as_string()
                .unwrap_or_else(|| "Plan submission failed".into()),
        )
    });
    prepared.finish(accepted);
    let confirmation = packet.confirm(dom, accepted);
    if let Some(error) = host_error.or(pending_error.filter(|_| status == 0)) {
        return Err((accepted, error));
    }
    confirmation.map_err(|error| (accepted, error))?;
    Ok(accepted)
}
