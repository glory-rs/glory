//! Borrowed `PlanShape` instantiation for Apace documents.
//!
//! Avoids cloning cached `Shape` declarations (`Vec<Piece>`, attribute maps,
//! and static text) or running per-child document-attachment passes while a
//! newly instantiated `Plan` is still detached.
use std::collections::HashSet;

use glory_html::PlanShape;
use glory_render::Plan;

use super::*;

impl Dom {
    pub(super) fn create_borrowed(&mut self, id: NodeId, shape: &Shape) -> Result<(), Error> {
        let display_placement = shape.display.clone();
        let image = shape
            .pieces
            .iter()
            .any(|piece| matches!(&piece.kind, Kind::Element { tag: "img", .. }))
            .then(|| ImageObserver::new(shape.revision));
        let physical_root = if shape.pieces.is_empty() {
            None
        } else {
            Some(shape.root_part()?)
        };
        let mut m = self.doc.mutate();
        let mut parts = BTreeMap::new();
        let mut properties = BTreeMap::new();
        let mut value_seed = None;
        let (first, last, park) = if shape.pieces.is_empty() {
            let park = m.create_element(tag("gly-park"), Vec::new());
            let first = m.create_comment_node("gly:group");
            let last = m.create_comment_node("gly:/group");
            m.append_children(park, &[first, last]);
            (first, last, Some(park))
        } else {
            for piece in &shape.pieces {
                let node = match &piece.kind {
                    Kind::Text(text) => m.create_text_node(text),
                    Kind::Element {
                        tag: name,
                        attributes,
                        properties: props,
                    } => {
                        let node = m.create_element(tag(name), Vec::new());
                        if *name == "textarea" {
                            // Apace creates its Parley editor lazily at layout,
                            // reading a textarea's child text rather than value.
                            // This private seed also covers changes before the
                            // first layout; it is not a semantic child or label.
                            let value = match props.get("value") {
                                Some(Property::Text(value)) => value.as_str(),
                                _ => "",
                            };
                            let seed = m.create_text_node(value);
                            m.append_children(node, &[seed]);
                            value_seed = Some(seed);
                        }
                        for (attr_name, value) in attributes {
                            m.set_attribute(node, attr(attr_name), value);
                            if *attr_name == "data-gly-virtual" {
                                // Unlike SSR preview, this document has a layout engine.
                                m.set_attribute(node, attr("data-gly-live"), "");
                            }
                        }
                        for (prop_name, value) in props {
                            properties.insert((piece.part, *prop_name), value.clone());
                        }
                        node
                    }
                };
                if let Some(parent) = piece.parent {
                    let parent = parts
                        .get(&parent)
                        .copied()
                        .ok_or_else(|| invariant("part order"))?;
                    m.append_children(parent, &[node]);
                }
                parts.insert(piece.part, node);
            }
            let root = parts
                .get(&physical_root.expect("non-group physical root"))
                .copied()
                .ok_or_else(|| invariant("no physical root part"))?;
            (root, root, None)
        };
        drop(m);
        let select = shape
            .select_options
            .clone()
            .map(|options| native_select::Control::create(&mut self.doc, first, options));
        if let Some(main) = parts.get(&Part::Main) {
            self.owners.insert(*main, id);
        }
        if let Some(control) = shape.control.and_then(|part| parts.get(&part)) {
            self.controls.insert(*control, id);
        }
        let pending = properties.keys().copied().collect();
        self.ranges.insert(
            id,
            Range {
                display_outlet: match &display_placement {
                    Some(glory_html::display::Placement::Outlet { frame, slot }) => {
                        Some((frame.clone(), *slot))
                    }
                    _ => None,
                },
                select,
                image,
                first,
                last,
                parts,
                children: shape.children,
                control: shape.control,
                edit: shape.edit,
                editing: Editing {
                    revision: shape.revision,
                    requested: shape.revision,
                    ..Editing::default()
                },
                properties,
                pending,
                value_seed,
                park,
            },
        );
        if let Some(glory_html::display::Placement::Root(frame)) = display_placement {
            self.create_display(id, frame)?;
        }
        self.reflect(id)?;
        Ok(())
    }

    fn place_detached_plan_child(&mut self, id: NodeId, parent: NodeId) -> Result<(), Error> {
        if self.range(id)?.display_outlet.is_some() {
            return self.place(id, Some(parent), None);
        }
        let nodes = self.nodes(id)?;
        let range = self.range(parent)?;
        let (target, end) = if range.parts.is_empty() {
            (
                self.doc
                    .get_node(range.last)
                    .and_then(|node| node.parent)
                    .ok_or_else(|| invariant("group has no parent"))?,
                Some(range.last),
            )
        } else {
            (
                range.part(range.children.ok_or_else(|| invariant("leaf parent"))?)?,
                None,
            )
        };
        let mut m = self.doc.mutate();
        if let Some(anchor) = end {
            m.insert_nodes_before(anchor, &nodes);
        } else {
            m.append_children(target, &nodes);
        }
        Ok(())
    }

    pub(super) fn create_plan_borrowed(
        &mut self,
        plan: &Plan,
        ids: &[NodeId],
        keys: &[u64],
        shape: &PlanShape,
    ) -> Result<(), Error> {
        shape.validate_instance(plan, ids, keys)?;
        let mut seen = HashSet::with_capacity(ids.len());
        for (index, (id, node_shape)) in ids.iter().zip(&shape.shapes).enumerate() {
            if self.ranges.contains_key(id) || !seen.insert(*id) {
                return Err(Error::DuplicateNode(*id));
            }
            if !node_shape.pieces.is_empty() {
                node_shape.root_part()?;
            }
            if let Some(parent) = shape.parents[index] {
                let parent_shape = &shape.shapes[parent];
                if !parent_shape.pieces.is_empty() && parent_shape.children.is_none() {
                    return Err(Error::InvalidProps("node has no HTML child slot"));
                }
            }
        }
        for (index, node_shape) in shape.shapes.iter().enumerate() {
            self.create_borrowed(ids[index], node_shape)?;
            if let Some(parent) = shape.parents[index] {
                self.place_detached_plan_child(ids[index], ids[parent])?;
            }
        }
        self.invalidate();
        Ok(())
    }
}
