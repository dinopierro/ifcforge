// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Surface colours of representation items (`IfcStyledItem`), of the faces
//! of tessellated items (`IfcIndexedColourMap`) and of materials
//! (`IfcMaterialDefinitionRepresentation`, or else the one surface style
//! named as the material).

use std::collections::HashMap;

use crate::Engine;
use crate::access::{Inst, list, number, reference, text};

/// A colour with opacity, components in 0..=1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Engine<'_> {
    /// The colour of a representation item, if a style gives one.
    pub fn item_color(&self, item: u64) -> Option<Color> {
        if self.styles.borrow().is_none() {
            let map = self.read_styles();
            *self.styles.borrow_mut() = Some(map);
        }
        self.styles
            .borrow()
            .as_ref()
            .and_then(|m| m.get(&item).copied())
    }

    /// Styled items by the item they style (one pass over the file).
    fn read_styles(&self) -> HashMap<u64, Color> {
        let mut map = HashMap::new();
        let Ok(ids) = self.r.model.instances_of("IfcStyledItem", true) else {
            return map;
        };
        for id in ids {
            let Ok(si) = self.r.inst(id) else { continue };
            let Some(item) = reference(self.r.attr(&si, "Item")) else {
                continue;
            };
            if let Some(c) = self.styled_item_color(&si) {
                map.entry(item).or_insert(c);
            }
        }
        map
    }

    /// The colour of a product's material, or of its type's material.
    pub fn material_color(&self, product: u64) -> Option<Color> {
        if self.materials.borrow().is_none() {
            let map = self.read_materials();
            *self.materials.borrow_mut() = Some(map);
        }
        self.materials
            .borrow()
            .as_ref()
            .and_then(|m| m.get(&product).copied())
    }

    /// Material colours by object (product or type), in one pass over the
    /// material relationships.
    fn read_materials(&self) -> HashMap<u64, Color> {
        let r = &self.r;
        let ids = |e: &str| r.model.instances_of(e, true).unwrap_or_default();
        // The colour of each IfcMaterial with a styled representation.
        let mut of_material: HashMap<u64, Color> = HashMap::new();
        for id in ids("IfcMaterialDefinitionRepresentation") {
            let Ok(d) = r.inst(id) else { continue };
            let Some(material) = reference(r.attr(&d, "RepresentedMaterial")) else {
                continue;
            };
            let colour = list(r.attr(&d, "Representations"))
                .iter()
                .filter_map(reference)
                .filter_map(|rep| r.inst(rep).ok())
                .flat_map(|rep| {
                    list(r.attr(&rep, "Items"))
                        .iter()
                        .filter_map(reference)
                        .collect::<Vec<_>>()
                })
                .filter_map(|item| r.inst(item).ok())
                .filter(|item| r.is(item, "IfcStyledItem"))
                .find_map(|item| self.styled_item_color(&item));
            if let Some(c) = colour {
                of_material.entry(material).or_insert(c);
            }
        }
        self.styles_by_name(&ids, &mut of_material);
        let mut map = HashMap::new();
        if of_material.is_empty() {
            return map;
        }
        for id in ids("IfcRelAssociatesMaterial") {
            let Ok(rel) = r.inst(id) else { continue };
            let Some(m) = reference(r.attr(&rel, "RelatingMaterial")) else {
                continue;
            };
            let Some(c) = self.definition_color(m, &of_material, 0) else {
                continue;
            };
            for o in list(r.attr(&rel, "RelatedObjects"))
                .iter()
                .filter_map(reference)
            {
                map.entry(o).or_insert(c);
            }
        }
        // Objects without a material of their own take their type's.
        for id in ids("IfcRelDefinesByType") {
            let Ok(rel) = r.inst(id) else { continue };
            let Some(c) =
                reference(r.attr(&rel, "RelatingType")).and_then(|t| map.get(&t).copied())
            else {
                continue;
            };
            for o in list(r.attr(&rel, "RelatedObjects"))
                .iter()
                .filter_map(reference)
            {
                map.entry(o).or_insert(c);
            }
        }
        map
    }

    /// A material that no representation styles takes the colour of the
    /// surface style of the same name (compared trimmed and ignoring case)
    /// when every surface style of that name gives one same colour. Not
    /// required by IFC: some exports keep a material's style (Revit's
    /// 'Glass', with its transparency) without linking it to anything.
    fn styles_by_name(
        &self,
        ids: &dyn Fn(&str) -> Vec<u64>,
        of_material: &mut HashMap<u64, Color>,
    ) {
        let r = &self.r;
        let key = |v: &ifcforge_step::Value| {
            text(v)
                .map(|t| t.trim().to_lowercase())
                .filter(|t| !t.is_empty())
        };
        let mut by_name: HashMap<String, Option<Color>> = HashMap::new();
        for id in ids("IfcSurfaceStyle") {
            let Ok(s) = r.inst(id) else { continue };
            let Some(name) = key(r.attr(&s, "Name")) else {
                continue;
            };
            let c = self.styled_item_color(&s);
            by_name
                .entry(name)
                .and_modify(|e| {
                    if *e != c {
                        *e = None;
                    }
                })
                .or_insert(c);
        }
        if by_name.values().all(Option::is_none) {
            return;
        }
        for id in ids("IfcMaterial") {
            if of_material.contains_key(&id) {
                continue;
            }
            let Ok(m) = r.inst(id) else { continue };
            if let Some(Some(c)) = key(r.attr(&m, "Name")).and_then(|n| by_name.get(&n)) {
                of_material.insert(id, *c);
            }
        }
    }

    /// The colour of a material definition: a material, or the first
    /// coloured material of a layer, profile or constituent set, a list or
    /// a usage.
    fn definition_color(
        &self,
        id: u64,
        of_material: &HashMap<u64, Color>,
        depth: u32,
    ) -> Option<Color> {
        if let Some(c) = of_material.get(&id) {
            return Some(*c);
        }
        if depth > 8 {
            return None;
        }
        let r = &self.r;
        let d = r.inst(id).ok()?;
        if r.is(&d, "IfcMaterial") {
            return None;
        }
        const PARTS: [&str; 7] = [
            "ForLayerSet",
            "ForProfileSet",
            "MaterialLayers",
            "MaterialProfiles",
            "MaterialConstituents",
            "Materials",
            "Material",
        ];
        for name in PARTS {
            let v = r.attr(&d, name);
            let parts: Vec<u64> = match reference(v) {
                Some(one) => vec![one],
                None => list(v).iter().filter_map(reference).collect(),
            };
            for part in parts {
                if let Some(c) = self.definition_color(part, of_material, depth + 1) {
                    return Some(c);
                }
            }
        }
        None
    }

    /// The surface colour of a styled item.
    /// The colour of each face of a tessellated face set
    /// (`IfcIndexedColourMap`): `None` for faces it leaves out.
    pub(crate) fn face_colors(&self, set: u64) -> Option<Vec<Option<Color>>> {
        if self.colour_maps.borrow().is_none() {
            let mut map = HashMap::new();
            for id in self
                .r
                .model
                .instances_of("IfcIndexedColourMap", true)
                .unwrap_or_default()
            {
                let Ok(m) = self.r.inst(id) else { continue };
                if let Some(to) = reference(self.r.attr(&m, "MappedTo")) {
                    map.entry(to).or_insert(id);
                }
            }
            *self.colour_maps.borrow_mut() = Some(map);
        }
        let id = self.colour_maps.borrow().as_ref()?.get(&set).copied()?;
        let r = &self.r;
        let m = r.inst(id).ok()?;
        // IFC4: Opacity; earlier drafts: Transparency.
        let alpha = number(r.attr(&m, "Opacity"))
            .map(|o| o.clamp(0.0, 1.0) as f32)
            .or_else(|| number(r.attr(&m, "Transparency")).map(|t| 1.0 - t.clamp(0.0, 1.0) as f32))
            .unwrap_or(1.0);
        let palette: Vec<Color> = r
            .attr_inst(&m, "Colours")
            .ok()
            .flatten()
            .map(|c| {
                list(r.attr(&c, "ColourList"))
                    .iter()
                    .map(|rgb| {
                        let v = list(rgb);
                        let ch = |i: usize| {
                            v.get(i).and_then(number).unwrap_or(0.0).clamp(0.0, 1.0) as f32
                        };
                        Color {
                            r: ch(0),
                            g: ch(1),
                            b: ch(2),
                            a: alpha,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(
            list(r.attr(&m, "ColourIndex"))
                .iter()
                .map(|i| number(i).and_then(|i| palette.get((i as usize).wrapping_sub(1)).copied()))
                .collect(),
        )
    }

    pub(crate) fn styled_item_color(&self, si: &Inst) -> Option<Color> {
        let r = &self.r;
        let mut todo: Vec<u64> = list(r.attr(si, "Styles"))
            .iter()
            .filter_map(reference)
            .collect();
        let mut seen = 0;
        while let Some(id) = todo.pop() {
            seen += 1;
            if seen > 64 {
                break;
            }
            let Ok(s) = r.inst(id) else { continue };
            if r.is(&s, "IfcPresentationStyleAssignment") || r.is(&s, "IfcSurfaceStyle") {
                todo.extend(list(r.attr(&s, "Styles")).iter().filter_map(reference));
            } else if r.is(&s, "IfcSurfaceStyleShading") {
                let Ok(Some(c)) = r.attr_inst(&s, "SurfaceColour") else {
                    continue;
                };
                let ch = |n: &str| number(r.attr(&c, n)).unwrap_or(0.8).clamp(0.0, 1.0) as f32;
                let t = number(r.attr(&s, "Transparency"))
                    .unwrap_or(0.0)
                    .clamp(0.0, 1.0) as f32;
                return Some(Color {
                    r: ch("Red"),
                    g: ch("Green"),
                    b: ch("Blue"),
                    a: 1.0 - t,
                });
            }
        }
        None
    }
}
