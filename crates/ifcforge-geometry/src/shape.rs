// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The shape of a product: its body representation as meshes, placed.

use std::rc::Rc;

use crate::access::{Inst, text};
use crate::drawing::{DrawStyle, Drawing, Light, Line, Text};
use crate::math::Transform;
use crate::solid::Piece;
use crate::{Engine, GeomError};

/// The meshes of a product in its own coordinates, and the placement that
/// brings them into the coordinates of the results.
#[derive(Debug, Clone, PartialEq)]
pub struct Shape {
    pub product: u64,
    pub placement: Transform,
    pub pieces: Vec<Piece>,
    /// Curves, hatching and symbols, as polylines.
    pub lines: Vec<Line>,
    /// Text literals.
    pub texts: Vec<Text>,
    /// Light sources.
    pub lights: Vec<Light>,
    /// Items that could not be meshed (the rest of the shape is kept).
    pub errors: Vec<GeomError>,
    /// The repairs made to the geometry as written.
    pub repairs: Vec<crate::Repair>,
}

/// Representation identifiers in order of preference for the body.
const BODY: [&str; 4] = ["Body", "Facetation", "Body-FallBack", "Body-Fallback"];

/// Representation types that describe volumes or surfaces.
const SOLID_TYPES: [&str; 16] = [
    "SweptSolid",
    "AdvancedSweptSolid",
    "Brep",
    "AdvancedBrep",
    "SurfaceModel",
    "Tessellation",
    "CSG",
    "Clipping",
    "SolidModel",
    "MappedRepresentation",
    "SectionedSurface",
    "AdvancedSurface",
    // Topology representations of structural surface members.
    "Face",
    "FaceSurface",
    "Shell",
    "ClosedShell",
];

impl Engine<'_> {
    /// The body representation of a product, if it has one.
    pub fn body_representation(
        &self,
        product: &Inst,
    ) -> Result<Option<std::rc::Rc<Inst>>, GeomError> {
        let r = &self.r;
        let Some(def) = r.attr_inst(product, "Representation")? else {
            return Ok(None);
        };
        let reps = r.insts(&def, "Representations")?;
        let ident = |rep: &Inst| {
            text(r.attr(rep, "RepresentationIdentifier"))
                .unwrap_or("")
                .to_string()
        };
        let kind = |rep: &Inst| {
            text(r.attr(rep, "RepresentationType"))
                .unwrap_or("")
                .to_string()
        };
        for want in BODY {
            if let Some(rep) = reps.iter().find(|p| ident(p).eq_ignore_ascii_case(want)) {
                return Ok(Some(rep.clone()));
            }
        }
        Ok(reps
            .iter()
            .find(|p| {
                let k = kind(p);
                SOLID_TYPES.iter().any(|t| t.eq_ignore_ascii_case(&k))
                    && !matches!(
                        ident(p).as_str(),
                        "Box" | "Axis" | "FootPrint" | "Annotation" | "Profile" | "Clearance"
                    )
            })
            .cloned())
    }

    /// The representations drawn besides the body, and whether the meshes
    /// of their items are taken: every one of an annotation or a grid but
    /// its bounding box (with meshes), every one of a product without a
    /// body (curves, texts and fill areas: an alignment's axis, the
    /// annotations of a referent), and the light sources of any product.
    fn drawing_representations(
        &self,
        product: &Inst,
        annotation: bool,
        body: bool,
    ) -> Vec<(Rc<Inst>, bool)> {
        let r = &self.r;
        let mut out = Vec::new();
        let Ok(Some(def)) = r.attr_inst(product, "Representation") else {
            return out;
        };
        let Ok(reps) = r.insts(&def, "Representations") else {
            return out;
        };
        for rep in reps {
            let ident = text(r.attr(&rep, "RepresentationIdentifier")).unwrap_or("");
            let kind = text(r.attr(&rep, "RepresentationType")).unwrap_or("");
            if annotation || !body {
                if !ident.eq_ignore_ascii_case("Box") {
                    out.push((rep, annotation));
                }
            } else if ident.eq_ignore_ascii_case("Lighting")
                || kind.eq_ignore_ascii_case("LightSource")
            {
                out.push((rep, false));
            }
        }
        out
    }

    /// The shape of a product (`None` when it has neither a body nor a
    /// drawing).
    pub fn product_shape(&self, product: u64) -> Result<Option<Shape>, GeomError> {
        let p = self.r.inst(product)?;
        let drawings = self.options.drawings;
        let grid = drawings && self.r.is(&p, "IfcGrid");
        let annotation = drawings && (grid || self.r.is(&p, "IfcAnnotation"));
        let body = if annotation {
            None
        } else {
            self.body_representation(&p)?
        };
        let mut others = if drawings {
            self.drawing_representations(&p, annotation, body.is_some())
        } else {
            Vec::new()
        };
        if let Some(b) = &body {
            others.retain(|(rep, _)| rep.id != b.id);
        }
        if body.is_none() && others.is_empty() && !grid {
            return Ok(None);
        }
        // A placement that cannot be read: the body where the product's
        // own coordinates are, and the error.
        let (placement, error) = match self.product_placement(product) {
            Ok(t) => (t, None),
            Err(e) => (self.frame(), Some(e)),
        };
        let placed = error.is_none();
        let mut shape = Shape {
            product,
            placement,
            pieces: Vec::new(),
            lines: Vec::new(),
            texts: Vec::new(),
            lights: Vec::new(),
            errors: error.into_iter().collect(),
            repairs: Vec::new(),
        };
        crate::repair::take();
        if let Some(rep) = &body {
            for item in self.r.insts(rep, "Items")? {
                crate::repair::set_item(item.id);
                match self.item(&item) {
                    Ok(pieces) => shape.pieces.extend(pieces),
                    Err(e) => shape.errors.push(e),
                }
            }
        }
        if shape.pieces.iter().any(|p| p.color.is_none())
            && let Some(c) = self.material_color(product)
        {
            for piece in shape.pieces.iter_mut().filter(|p| p.color.is_none()) {
                piece.color = Some(c);
            }
        }
        // Openings are placed relative to the element: not cut when its
        // placement is unknown.
        if self.options.openings && placed && body.is_some() {
            self.subtract_openings(&p, &mut shape);
        }
        if drawings {
            let mut d = Drawing::default();
            let none = DrawStyle::default();
            let reps = body.iter().map(|b| (b.clone(), false)).chain(others);
            for (rep, meshes) in reps {
                for item in self.r.insts(&rep, "Items")? {
                    crate::repair::set_item(item.id);
                    if let Err(e) = self.draw(&item, &Transform::IDENTITY, &none, meshes, 0, &mut d)
                    {
                        // The body's items report their errors once.
                        if !shape.errors.contains(&e) {
                            d.errors.push(e);
                        }
                    }
                }
            }
            if grid {
                let (lines, tags) = (d.lines.is_empty(), d.texts.is_empty());
                if lines || tags {
                    self.grid_axes(&p, lines, tags, &mut d);
                }
            }
            shape.pieces.extend(d.pieces);
            shape.lines = d.lines;
            shape.texts = d.texts;
            shape.lights = d.lights;
            shape.errors.extend(d.errors);
            if body.is_none()
                && shape.pieces.is_empty()
                && shape.lines.is_empty()
                && shape.texts.is_empty()
                && shape.lights.is_empty()
                && shape.errors.is_empty()
            {
                self.r.trim();
                crate::repair::take();
                return Ok(None);
            }
        }
        shape.repairs = crate::repair::take();
        self.r.trim();
        Ok(Some(shape))
    }
}
