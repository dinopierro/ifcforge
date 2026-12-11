// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The shape of a product: its body representation as meshes, placed.

use crate::access::{Inst, text};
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

    /// The shape of a product (`None` when it has no body).
    pub fn product_shape(&self, product: u64) -> Result<Option<Shape>, GeomError> {
        let p = self.r.inst(product)?;
        let Some(rep) = self.body_representation(&p)? else {
            return Ok(None);
        };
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
            errors: error.into_iter().collect(),
            repairs: Vec::new(),
        };
        crate::repair::take();
        for item in self.r.insts(&rep, "Items")? {
            crate::repair::set_item(item.id);
            match self.item(&item) {
                Ok(pieces) => shape.pieces.extend(pieces),
                Err(e) => shape.errors.push(e),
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
        if self.options.openings && placed {
            self.subtract_openings(&p, &mut shape);
        }
        shape.repairs = crate::repair::take();
        self.r.trim();
        Ok(Some(shape))
    }
}
