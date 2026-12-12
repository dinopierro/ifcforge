// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The ifcforge geometry engine: turns the geometric representations of an
//! IFC model into triangle meshes, placed in project or map coordinates.
//!
//! Everything is computed in double precision, in metres and radians,
//! whatever the units of the file. Placements follow the IFC functions
//! (IfcBuildAxes, IfcBaseAxis...), and the georeferencing a file declares
//! (`IfcMapConversion`, `IfcMapConversionScaled`, `IfcRigidOperation`, or
//! the IFC2x3 property sets) is applied in [`Coordinates::Map`].

mod access;
mod alignment;
mod boolean;
pub mod curve;
pub mod drawing;
pub mod export;
mod georef;
pub mod image;
pub mod math;
pub mod mesh;
mod placement;
pub mod profile;
pub mod quality;
pub mod repair;
mod shape;
pub mod solid;
mod style;
mod surface;
pub mod texture;
pub mod triangulate;
mod units;

use std::cell::RefCell;
use std::collections::HashMap;

use ifcforge_model::Model;

pub use access::Reader;
pub use boolean::{BoolOp, boolean, boolean_with};
pub use curve::{Curve, Tol};
pub use drawing::{Light, LightKind, Line, Text, TextPath};
pub use export::ExportSummary;
pub use georef::{Crs, GeorefMethod, Georeference, Location, SiteLocation};
pub use math::{Aabb, Transform, Vec2, Vec3};
pub use mesh::Mesh;
pub use profile::{Profile, Region};
pub use repair::{Repair, RepairKind};
pub use shape::Shape;
pub use solid::Piece;
pub use style::Color;
pub use units::Units;

/// A problem with the geometry of an instance.
#[derive(Debug, Clone, PartialEq)]
pub struct GeomError {
    pub instance: Option<u64>,
    pub message: String,
}

impl GeomError {
    pub fn at(instance: u64, message: impl Into<String>) -> GeomError {
        GeomError {
            instance: Some(instance),
            message: message.into(),
        }
    }

    pub fn new(message: impl Into<String>) -> GeomError {
        GeomError {
            instance: None,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for GeomError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.instance {
            Some(i) => write!(f, "#{i}: {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for GeomError {}

/// One level of [`Engine::nesting`], released when dropped.
pub(crate) struct Nested<'a>(&'a std::cell::Cell<u32>);

impl Drop for Nested<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get().saturating_sub(1));
    }
}

impl Engine<'_> {
    /// Enters a point defined by other geometry, refusing past 16 levels.
    pub(crate) fn nest(&self, at: u64) -> Result<Nested<'_>, GeomError> {
        let n = self.nesting.get();
        if n >= 16 {
            return Err(GeomError::at(
                at,
                "points defined on curves are nested too deeply (or on themselves)",
            ));
        }
        self.nesting.set(n + 1);
        Ok(Nested(&self.nesting))
    }
}

/// The coordinate system of the results.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Coordinates {
    /// The project's engineering coordinates (the world coordinate system
    /// of the model context applied).
    Project,
    /// Map coordinates when the file is georeferenced (eastings,
    /// northings, height, in metres), else project coordinates.
    #[default]
    Map,
}

/// How geometry is computed.
#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    pub coordinates: Coordinates,
    /// The largest distance, in metres, between a curve and the segments
    /// that approximate it.
    pub chord_tolerance: f64,
    /// The largest angle, in radians, between two segments of a curve.
    pub angle_tolerance: f64,
    /// Segments for a full circle, at most.
    pub max_circle_segments: usize,
    /// Whether openings (`IfcRelVoidsElement`) are cut from the elements.
    pub openings: bool,
    /// Whether spaces, spatial zones and external spatial elements are
    /// among the products exported.
    pub spaces: bool,
    /// The folder image textures (`IfcImageTexture`) are read from, when
    /// their reference is a relative path; `None`: no files are read.
    pub texture_dir: Option<std::path::PathBuf>,
    /// Whether drawings are produced: annotations and grids (lines, texts,
    /// fill areas, symbols), the curves, texts and fill areas of bodies,
    /// and light sources.
    pub drawings: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            coordinates: Coordinates::Map,
            chord_tolerance: 0.001,
            angle_tolerance: 0.2,
            max_circle_segments: 128,
            openings: true,
            spaces: false,
            texture_dir: None,
            drawings: true,
        }
    }
}

/// Geometry of one model.
pub struct Engine<'m> {
    pub(crate) r: Reader<'m>,
    pub units: Units,
    pub location: Location,
    pub options: Options,
    pub(crate) placements: RefCell<HashMap<u64, Transform>>,
    pub(crate) styles: RefCell<Option<HashMap<u64, Color>>>,
    pub(crate) materials: RefCell<Option<HashMap<u64, Color>>>,
    pub(crate) voids: RefCell<Option<HashMap<u64, Vec<u64>>>>,
    /// `IfcIndexedColourMap` by the face set it colours.
    pub(crate) colour_maps: RefCell<Option<HashMap<u64, u64>>>,
    pub(crate) textures: RefCell<Option<texture::TextureIndex>>,
    /// The texture of the last face meshed with an `IfcTextureMap`.
    pub(crate) face_texture: std::cell::Cell<Option<u64>>,
    pub(crate) curves: RefCell<HashMap<u64, std::rc::Rc<curve::Curve>>>,
    /// The styled item of each item (drawing styles).
    pub(crate) draw_styles: RefCell<Option<HashMap<u64, u64>>>,
    /// Points defined on curves and surfaces being computed, one inside
    /// another (a curve placed on a point of itself never ends).
    pub(crate) nesting: std::cell::Cell<u32>,
    /// Points closer than this are one (metres): the `Precision` of the
    /// 3D model context, from 0.1 µm to 1 mm (0.01 mm when absent).
    pub precision: f64,
}

impl std::fmt::Debug for Engine<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("units", &self.units)
            .field("location", &self.location)
            .finish()
    }
}

impl<'m> Engine<'m> {
    pub fn new(model: &'m Model, options: Options) -> Engine<'m> {
        let r = Reader::new(model);
        let units = Units::of_project(&r);
        let mut e = Engine {
            r,
            units,
            location: Location::default(),
            options,
            placements: RefCell::default(),
            styles: RefCell::default(),
            materials: RefCell::default(),
            voids: RefCell::default(),
            colour_maps: RefCell::default(),
            textures: RefCell::default(),
            face_texture: std::cell::Cell::default(),
            curves: RefCell::default(),
            draw_styles: RefCell::default(),
            nesting: std::cell::Cell::new(0),
            precision: 1e-5,
        };
        e.precision = e.model_precision();
        let units = e.units.clone();
        e.location = Location::read(&e.r, &units, &e);
        e
    }

    /// The precision of the first 3D model context that gives one.
    fn model_precision(&self) -> f64 {
        let r = &self.r;
        let ids = r
            .model
            .instances_of("IfcGeometricRepresentationContext", false)
            .unwrap_or_default();
        let mut best: Option<f64> = None;
        for id in ids {
            let Ok(c) = r.inst(id) else { continue };
            let dim = access::number(r.attr(&c, "CoordinateSpaceDimension")).unwrap_or(0.0);
            let Some(p) = access::number(r.attr(&c, "Precision")) else {
                continue;
            };
            let model = access::text(r.attr(&c, "ContextType"))
                .is_some_and(|t| t.eq_ignore_ascii_case("Model"));
            if dim == 3.0 && p > 0.0 && p.is_finite() && (best.is_none() || model) {
                best = Some(p * self.units.length);
                if model {
                    break;
                }
            }
        }
        best.unwrap_or(1e-5).clamp(1e-7, 1e-3)
    }

    pub fn reader(&self) -> &Reader<'m> {
        &self.r
    }

    /// Whether results are in map coordinates.
    pub fn in_map_coordinates(&self) -> bool {
        self.options.coordinates == Coordinates::Map && self.map_transform().is_some()
    }

    fn map_transform(&self) -> Option<Transform> {
        self.location.georeference.as_ref().and_then(|g| g.to_map)
    }

    /// From coordinates relative to the world coordinate system (object
    /// placements) to the coordinates of the results.
    pub fn frame(&self) -> Transform {
        match (self.options.coordinates, self.map_transform()) {
            (Coordinates::Map, Some(m)) => m,
            _ => self.location.world,
        }
    }

    /// The placement of a product (its `ObjectPlacement`) in the
    /// coordinates of the results.
    pub fn product_placement(&self, product: u64) -> Result<Transform, GeomError> {
        let p = self.r.inst(product)?;
        let local = match access::reference(self.r.attr(&p, "ObjectPlacement")) {
            Some(id) => self.object_placement(id)?,
            None => Transform::IDENTITY,
        };
        Ok(self.frame().then_after(&local))
    }
}

/// The geometry of products for federation by shape
/// ([`ifcforge_model::federate::ElementMerge::Shape`]): bounds in project
/// coordinates and volume, with openings left uncut (the models of one
/// element may cut it differently).
pub fn federation_shapes() -> ifcforge_model::federate::Shapes {
    std::rc::Rc::new(|model: &ifcforge_model::Model| {
        let engine = Engine::new(
            model,
            Options {
                coordinates: Coordinates::Project,
                openings: false,
                spaces: true,
                drawings: false,
                ..Options::default()
            },
        );
        Box::new(move |id: u64| {
            let shape = engine.product_shape(id).ok()??;
            let mut lo = [f64::INFINITY; 3];
            let mut hi = [f64::NEG_INFINITY; 3];
            let mut volume = 0.0;
            for p in &shape.pieces {
                volume += p.mesh.volume().abs();
                for v in &p.mesh.positions {
                    let w = shape.placement.point(*v);
                    for (i, c) in [w.x, w.y, w.z].into_iter().enumerate() {
                        lo[i] = lo[i].min(c);
                        hi[i] = hi[i].max(c);
                    }
                }
            }
            (lo[0] <= hi[0]).then_some(ifcforge_model::federate::ShapeSize { lo, hi, volume })
        })
    })
}
