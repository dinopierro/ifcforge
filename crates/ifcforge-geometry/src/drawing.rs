// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Drawing and presentation: curves as lines, annotation fill areas with
//! their colour, hatching and tiles, text literals, symbols, dimensions and
//! callouts, and light sources.
//!
//! Lines are polylines and texts are placed strings with their style:
//! neither has an area to triangulate, so they are returned beside the
//! meshes of a shape, in the same product coordinates.

use std::collections::HashMap;
use std::f64::consts::TAU;

use crate::access::{Inst, item, list, number, reference, text, type_name};
use crate::math::{Transform, Vec2, Vec3, v2, v3};
use crate::mesh::Mesh;
use crate::solid::Piece;
use crate::style::Color;
use crate::{Engine, GeomError};

/// Hatch lines of one fill area, at most.
const MAX_HATCH_LINES: i64 = 20_000;
/// Tiles of one fill area, at most.
const MAX_TILES: i64 = 20_000;

/// A polyline.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    /// The representation item it comes from.
    pub item: u64,
    pub color: Option<Color>,
    /// Product coordinates, metres.
    pub points: Vec<Vec3>,
}

/// The direction a text runs in (`IfcTextPath`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextPath {
    Left,
    Right,
    Up,
    Down,
}

impl TextPath {
    pub fn name(self) -> &'static str {
        match self {
            TextPath::Left => "left",
            TextPath::Right => "right",
            TextPath::Up => "up",
            TextPath::Down => "down",
        }
    }

    /// 0 left, 1 right, 2 up, 3 down.
    pub fn code(self) -> u32 {
        self as u32
    }
}

/// A text literal.
#[derive(Debug, Clone, PartialEq)]
pub struct Text {
    pub item: u64,
    pub color: Option<Color>,
    pub literal: String,
    /// The text's own coordinates: x along the baseline, y up the
    /// characters, origin at the placement (product coordinates, metres,
    /// orthonormal axes).
    pub placement: Transform,
    pub path: TextPath,
    /// Width and height of the box the text is written in (metres).
    pub extent: Option<[f64; 2]>,
    /// Where the placement is on that box: `bottom-left`, `center`,
    /// `top-right`...
    pub alignment: Option<String>,
    /// The font family.
    pub font: Option<String>,
    /// The height of the characters (metres).
    pub size: Option<f64>,
}

/// The kind of a light source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LightKind {
    Ambient,
    Directional,
    Positional,
    Spot,
    Goniometric,
}

impl LightKind {
    pub fn name(self) -> &'static str {
        match self {
            LightKind::Ambient => "ambient",
            LightKind::Directional => "directional",
            LightKind::Positional => "positional",
            LightKind::Spot => "spot",
            LightKind::Goniometric => "goniometric",
        }
    }

    /// 0 ambient, 1 directional, 2 positional, 3 spot, 4 goniometric.
    pub fn code(self) -> u32 {
        self as u32
    }
}

/// A light source (`IfcLightSource`), as the file gives it.
#[derive(Debug, Clone, PartialEq)]
pub struct Light {
    pub item: u64,
    pub kind: LightKind,
    pub name: String,
    /// `LightColour` (white when unreadable).
    pub color: Color,
    /// `Intensity` and `AmbientIntensity`, ratios from 0 to 1.
    pub intensity: Option<f64>,
    pub ambient_intensity: Option<f64>,
    /// Product coordinates, metres (the origin for ambient and directional
    /// lights).
    pub position: Vec3,
    /// The direction the light shines in, unit (down when it has none).
    pub direction: Vec3,
    /// How far it reaches (metres).
    pub radius: Option<f64>,
    /// Constant, distance and quadric attenuation.
    pub attenuation: [f64; 3],
    /// Spot lights: the half-angles of the cone and of its full-intensity
    /// beam (radians), and the concentration exponent.
    pub spread_angle: Option<f64>,
    pub beam_width_angle: Option<f64>,
    pub concentration: Option<f64>,
    /// Goniometric lights: lumens and kelvins.
    pub luminous_flux: Option<f64>,
    pub colour_temperature: Option<f64>,
}

/// What the drawing items of a representation give.
#[derive(Debug, Default)]
pub(crate) struct Drawing {
    pub pieces: Vec<Piece>,
    pub lines: Vec<Line>,
    pub texts: Vec<Text>,
    pub lights: Vec<Light>,
    pub errors: Vec<GeomError>,
}

/// The presentation styles that apply to an item (its own over the ones
/// of the items that contain it).
#[derive(Debug, Clone, Default)]
pub(crate) struct DrawStyle {
    curve: Option<Color>,
    /// Whether an `IfcFillAreaStyle` applies, and its fill styles.
    fill_style: bool,
    fills: Vec<Fill>,
    text: Option<Color>,
    font: Option<String>,
    size: Option<f64>,
    symbol: Option<Color>,
    /// The origin of hatching and tiles (`FillStyleTarget`, IFC2x3).
    target: Option<Vec2>,
}

impl DrawStyle {
    fn over(mut self, parent: &DrawStyle) -> DrawStyle {
        self.curve = self.curve.or(parent.curve);
        if !self.fill_style {
            self.fill_style = parent.fill_style;
            self.fills = parent.fills.clone();
        }
        self.text = self.text.or(parent.text);
        self.font = self.font.or_else(|| parent.font.clone());
        self.size = self.size.or(parent.size);
        self.symbol = self.symbol.or(parent.symbol);
        self.target = self.target.or(parent.target);
        self
    }
}

#[derive(Debug, Clone)]
enum Fill {
    Colour(Color),
    Hatching {
        color: Option<Color>,
        /// From one hatch line to the next.
        step: Vec2,
        /// A point of the first hatch line.
        origin: Vec2,
        angle: f64,
    },
    Tiles {
        pattern: [Vec2; 2],
        tiles: Vec<u64>,
        scale: f64,
    },
}

/// A plane frame of a planar region: 2D coordinates in it and back.
struct Frame {
    x: Vec3,
    y: Vec3,
    o: Vec3,
}

impl Frame {
    /// The xy plane of the item when the region lies parallel to it (so
    /// that hatch angles are measured from its x axis), else a frame in
    /// the region's plane.
    fn of(points: &[Vec3]) -> Frame {
        let o = points.first().copied().unwrap_or(Vec3::ZERO);
        let n = crate::mesh::newell(points).normalized().unwrap_or(Vec3::Z);
        if n.z.abs() > 1.0 - 1e-9 {
            return Frame {
                x: Vec3::X,
                y: Vec3::Y,
                o: v3(0.0, 0.0, o.z),
            };
        }
        let x = (Vec3::X - n * n.x)
            .normalized()
            .unwrap_or_else(|| n.any_perpendicular());
        let y = n.cross(x);
        Frame {
            x,
            y,
            o: n * n.dot(o),
        }
    }

    fn to2(&self, p: Vec3) -> Vec2 {
        v2((p - self.o).dot(self.x), (p - self.o).dot(self.y))
    }

    fn to3(&self, p: Vec2) -> Vec3 {
        self.o + self.x * p.x + self.y * p.y
    }
}

/// Whether `p` is inside rings taken together by the even-odd rule.
fn inside(rings: &[Vec<Vec2>], p: Vec2) -> bool {
    let mut c = false;
    for r in rings {
        for i in 0..r.len() {
            let (a, b) = (r[i], r[(i + 1) % r.len()]);
            if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (b.x - a.x) * (p.y - a.y) / (b.y - a.y) {
                c = !c;
            }
        }
    }
    c
}

/// The parameters (0..1) where segment `p q` crosses the edges of the
/// rings.
fn crossings(rings: &[Vec<Vec2>], p: Vec2, q: Vec2, out: &mut Vec<f64>) {
    let d = q - p;
    for r in rings {
        for i in 0..r.len() {
            let (a, b) = (r[i], r[(i + 1) % r.len()]);
            let e = b - a;
            let den = d.cross(e);
            if den.abs() < 1e-300 {
                continue;
            }
            let t = (a - p).cross(e) / den;
            let u = (a - p).cross(d) / den;
            if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u) {
                out.push(t);
            }
        }
    }
}

/// The parts of polyline `pts` inside the rings.
fn clip_polyline(rings: &[Vec<Vec2>], pts: &[Vec2]) -> Vec<Vec<Vec2>> {
    let mut runs: Vec<Vec<Vec2>> = Vec::new();
    let mut ts = Vec::new();
    for w in pts.windows(2) {
        let (p, q) = (w[0], w[1]);
        ts.clear();
        ts.push(0.0);
        ts.push(1.0);
        crossings(rings, p, q, &mut ts);
        ts.sort_by(f64::total_cmp);
        for k in 0..ts.len() - 1 {
            let (a, b) = (ts[k], ts[k + 1]);
            if b - a < 1e-12 || !inside(rings, p.lerp(q, (a + b) / 2.0)) {
                continue;
            }
            let (s, e) = (p.lerp(q, a), p.lerp(q, b));
            match runs.last_mut() {
                Some(run) if run.last().is_some_and(|l| (*l - s).length() < 1e-12) => run.push(e),
                _ => runs.push(vec![s, e]),
            }
        }
    }
    runs
}

/// Hatch lines through `origin` along `angle`, `step` apart, inside the
/// rings.
fn hatch(
    rings: &[Vec<Vec2>],
    angle: f64,
    origin: Vec2,
    step: Vec2,
) -> Result<Vec<[Vec2; 2]>, String> {
    let dir = v2(angle.cos(), angle.sin());
    let nrm = dir.perp();
    let dist = step.dot(nrm);
    if dist.is_nan() || dist.abs() <= 1e-9 || !origin.is_finite() || !step.is_finite() {
        return Err("the hatch lines are not apart".into());
    }
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for p in rings.iter().flatten() {
        let k = (*p - origin).dot(nrm) / dist;
        lo = lo.min(k);
        hi = hi.max(k);
    }
    if !(lo.is_finite() && hi.is_finite()) {
        return Ok(Vec::new());
    }
    let (k0, k1) = (lo.floor() as i64, hi.ceil() as i64);
    if k1 - k0 > MAX_HATCH_LINES {
        return Err(format!(
            "the hatching would need {} lines: not drawn",
            k1 - k0
        ));
    }
    let mut out = Vec::new();
    let mut ss = Vec::new();
    for k in k0..=k1 {
        let q = origin + step * k as f64;
        ss.clear();
        for r in rings {
            for i in 0..r.len() {
                let (a, b) = (r[i], r[(i + 1) % r.len()]);
                let (sa, sb) = ((a - q).dot(nrm), (b - q).dot(nrm));
                if (sa > 0.0) != (sb > 0.0) {
                    let x = a.lerp(b, sa / (sa - sb));
                    ss.push((x - q).dot(dir));
                }
            }
        }
        ss.sort_by(f64::total_cmp);
        for pair in ss.chunks_exact(2) {
            if pair[1] - pair[0] > 1e-12 {
                out.push([q + dir * pair[0], q + dir * pair[1]]);
            }
        }
    }
    Ok(out)
}

/// A circle of `n` points.
fn circle(r: f64, n: usize) -> Vec<Vec2> {
    (0..=n)
        .map(|i| {
            let a = TAU * i as f64 / n as f64;
            v2(r * a.cos(), r * a.sin())
        })
        .collect()
}

fn closed(mut p: Vec<Vec2>) -> Vec<Vec2> {
    if let Some(f) = p.first().copied() {
        p.push(f);
    }
    p
}

/// A predefined symbol at unit size: its polylines, the region it fills,
/// and the glyph it is written with instead.
type SymbolShape = (Vec<Vec<Vec2>>, Option<Vec<Vec2>>, Option<&'static str>);

fn predefined_symbol(name: &str) -> SymbolShape {
    let arrow = vec![v2(0.0, 0.0), v2(-1.0, 1.0 / 6.0), v2(-1.0, -1.0 / 6.0)];
    let square = |h: f64| vec![v2(-h, -h), v2(h, -h), v2(h, h), v2(-h, h)];
    let glyph = |g: &'static str| (Vec::new(), None, Some(g));
    match name {
        // Terminators: the tip at the origin, pointing along x.
        "filled arrow" => (vec![closed(arrow.clone())], Some(arrow), None),
        "blanked arrow" | "unfilled arrow" => (vec![closed(arrow)], None, None),
        "open arrow" => (vec![vec![arrow[1], arrow[0], arrow[2]]], None, None),
        "slash" => (vec![vec![v2(-0.5, -0.5), v2(0.5, 0.5)]], None, None),
        "filled dot" | "dot" => {
            let c = circle(0.25, 24);
            (vec![c.clone()], Some(c[..24].to_vec()), None)
        }
        "blanked dot" | "origin" | "dimension origin" => (vec![circle(0.25, 24)], None, None),
        "filled box" => (vec![closed(square(0.25))], Some(square(0.25)), None),
        "blanked box" => (vec![closed(square(0.25))], None, None),
        "integral symbol" => glyph("∫"),
        // Point markers.
        "asterisk" => (
            (0..3)
                .map(|i| {
                    let a = std::f64::consts::PI * i as f64 / 3.0 + std::f64::consts::FRAC_PI_2;
                    let d = v2(a.cos(), a.sin()) * 0.5;
                    vec![-d, d]
                })
                .collect(),
            None,
            None,
        ),
        "circle" => (vec![circle(0.5, 32)], None, None),
        "plus" => (
            vec![
                vec![v2(-0.5, 0.0), v2(0.5, 0.0)],
                vec![v2(0.0, -0.5), v2(0.0, 0.5)],
            ],
            None,
            None,
        ),
        "square" => (vec![closed(square(0.5))], None, None),
        "triangle" => (
            vec![closed(vec![v2(-0.5, -0.4), v2(0.5, -0.4), v2(0.0, 0.5)])],
            None,
            None,
        ),
        "x" => (
            vec![
                vec![v2(-0.5, -0.5), v2(0.5, 0.5)],
                vec![v2(-0.5, 0.5), v2(0.5, -0.5)],
            ],
            None,
            None,
        ),
        // Dimension symbols, as glyphs.
        "diameter" => glyph("⌀"),
        "radius" => glyph("R"),
        "plus minus" => glyph("±"),
        "arc length" => glyph("⌒"),
        "conical taper" => glyph("⌲"),
        "counterbore" => glyph("⌴"),
        "countersink" => glyph("⌵"),
        "depth" => glyph("↧"),
        "slope" => glyph("⌳"),
        "spherical diameter" => glyph("S⌀"),
        "spherical radius" => glyph("SR"),
        _ => (Vec::new(), None, None),
    }
}

/// The transformation with its axes made unit (scale removed).
fn orthonormal(t: &Transform) -> Transform {
    let x = t.x.normalized().unwrap_or(Vec3::X);
    let z = x.cross(t.y).normalized().unwrap_or(Vec3::Z);
    let y = z.cross(x);
    Transform { x, y, z, t: t.t }
}

fn mean_scale(t: &Transform) -> f64 {
    let s = (t.x.length() + t.y.length()) / 2.0;
    if s.is_finite() && s > 0.0 { s } else { 1.0 }
}

impl Engine<'_> {
    /// A colour (`IfcColourRgb`, `IfcDraughtingPreDefinedColour`).
    pub(crate) fn colour(&self, c: &Inst) -> Option<Color> {
        let r = &self.r;
        if r.is(c, "IfcColourRgb") {
            let ch = |n: &str| number(r.attr(c, n)).unwrap_or(0.0).clamp(0.0, 1.0) as f32;
            return Some(Color {
                r: ch("Red"),
                g: ch("Green"),
                b: ch("Blue"),
                a: 1.0,
            });
        }
        if r.is(c, "IfcDraughtingPreDefinedColour") {
            let (red, g, b) = match text(r.attr(c, "Name"))?.to_ascii_lowercase().as_str() {
                "black" => (0.0, 0.0, 0.0),
                "red" => (1.0, 0.0, 0.0),
                "green" => (0.0, 1.0, 0.0),
                "blue" => (0.0, 0.0, 1.0),
                "yellow" => (1.0, 1.0, 0.0),
                "magenta" => (1.0, 0.0, 1.0),
                "cyan" => (0.0, 1.0, 1.0),
                "white" => (1.0, 1.0, 1.0),
                _ => return None,
            };
            return Some(Color {
                r: red,
                g,
                b,
                a: 1.0,
            });
        }
        None
    }

    fn colour_attr(&self, inst: &Inst, name: &str) -> Option<Color> {
        let c = self.r.attr_inst(inst, name).ok()??;
        self.colour(&c)
    }

    /// A length of a size select (`IfcLengthMeasure`,
    /// `IfcPositiveLengthMeasure`), in metres.
    fn size_length(&self, inst: &Inst, name: &str) -> Option<f64> {
        let v = self.r.attr(inst, name);
        let t = type_name(v).unwrap_or("IFCLENGTHMEASURE");
        let n = number(v)?;
        (t.contains("LENGTHMEASURE") && n > 0.0 && n.is_finite()).then_some(n * self.units.length)
    }

    /// A vector (`IfcVector`) in the xy plane, metres.
    fn vector2(&self, v: &Inst) -> Result<Vec2, GeomError> {
        let r = &self.r;
        let d = self.direction(&*r.need_inst(v, "Orientation")?)?;
        let m = r.opt_f64(v, "Magnitude").unwrap_or(1.0) * self.units.length;
        let d = v2(d.x, d.y).normalized().unwrap_or(v2(1.0, 0.0));
        Ok(d * m)
    }

    /// A vector of an `IfcOneDirectionRepeatFactor` or an `IfcVector`.
    fn repeat_vector(&self, v: &Inst, name: &str) -> Result<Option<Vec2>, GeomError> {
        let r = &self.r;
        if r.is(v, "IfcVector") {
            return self.vector2(v).map(Some);
        }
        match r.attr_inst(v, name)? {
            Some(x) => self.vector2(&x).map(Some),
            None => Ok(None),
        }
    }

    /// The styled item of every item, the first one (one pass over the
    /// file).
    fn styled_item_of(&self, item: u64) -> Option<u64> {
        if self.draw_styles.borrow().is_none() {
            let mut map = HashMap::new();
            for id in self
                .r
                .model
                .instances_of("IfcStyledItem", true)
                .unwrap_or_default()
            {
                let Ok(si) = self.r.inst(id) else { continue };
                if let Some(it) = reference(self.r.attr(&si, "Item")) {
                    map.entry(it).or_insert(id);
                }
            }
            *self.draw_styles.borrow_mut() = Some(map);
        }
        self.draw_styles
            .borrow()
            .as_ref()
            .and_then(|m| m.get(&item).copied())
    }

    /// The presentation styles of a styled item.
    fn draw_style(&self, si: &Inst) -> DrawStyle {
        let r = &self.r;
        let mut s = DrawStyle::default();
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
            let Ok(st) = r.inst(id) else { continue };
            if r.is(&st, "IfcPresentationStyleAssignment") {
                todo.extend(list(r.attr(&st, "Styles")).iter().filter_map(reference));
            } else if r.is(&st, "IfcCurveStyle") {
                s.curve = s.curve.or(self.colour_attr(&st, "CurveColour"));
            } else if r.is(&st, "IfcFillAreaStyle") && !s.fill_style {
                s.fill_style = true;
                for f in list(r.attr(&st, "FillStyles")).iter().filter_map(reference) {
                    let Ok(f) = r.inst(f) else { continue };
                    if let Some(c) = self.colour(&f) {
                        s.fills.push(Fill::Colour(c));
                    } else if r.is(&f, "IfcFillAreaStyleHatching") {
                        if let Ok(h) = self.hatching(&f) {
                            s.fills.push(h);
                        }
                    } else if r.is(&f, "IfcFillAreaStyleTiles")
                        && let Ok(t) = self.tiles(&f)
                    {
                        s.fills.push(t);
                    }
                }
            } else if r.is(&st, "IfcTextStyle") {
                if let Ok(Some(a)) = r.attr_inst(&st, "TextCharacterAppearance") {
                    s.text = s.text.or(self.colour_attr(&a, "Colour"));
                }
                if let Ok(Some(f)) = r.attr_inst(&st, "TextFontStyle") {
                    if r.is(&f, "IfcTextStyleFontModel") {
                        s.font = list(r.attr(&f, "FontFamily"))
                            .iter()
                            .find_map(text)
                            .map(str::to_string);
                        s.size = self.size_length(&f, "FontSize");
                    } else if let Some(n) = text(r.attr(&f, "Name")) {
                        s.font = Some(n.to_string());
                    }
                }
                if s.size.is_none()
                    && let Ok(Some(b)) = r.attr_inst(&st, "TextStyle")
                    && r.is(&b, "IfcTextStyleWithBoxCharacteristics")
                {
                    s.size = self.size_length(&b, "BoxHeight");
                }
            } else if r.is(&st, "IfcSymbolStyle") {
                s.symbol = self.colour_attr(&st, "StyleOfSymbol");
            }
        }
        s
    }

    fn hatching(&self, h: &Inst) -> Result<Fill, GeomError> {
        let r = &self.r;
        let color = r
            .attr_inst(h, "HatchLineAppearance")?
            .and_then(|c| self.colour_attr(&c, "CurveColour"));
        let angle = number(r.attr(h, "HatchLineAngle")).unwrap_or(0.0) * self.units.angle;
        let dir = v2(angle.cos(), angle.sin());
        let next = r.attr(h, "StartOfNextHatchLine");
        let step = match reference(next) {
            Some(id) => {
                let v = r.inst(id)?;
                self.repeat_vector(&v, "RepeatFactor")?
                    .ok_or_else(|| GeomError::at(h.id, "the hatch line distance is missing"))?
            }
            None => {
                let d = number(next)
                    .ok_or_else(|| GeomError::at(h.id, "the hatch line distance is missing"))?
                    * self.units.length;
                dir.perp() * d
            }
        };
        let pt = |name: &str| -> Result<Vec2, GeomError> {
            Ok(match r.attr_inst(h, name)? {
                Some(p) => self.point(&p)?.xy(),
                None => Vec2::ZERO,
            })
        };
        let origin = pt("PointOfReferenceHatchLine")? + pt("PatternStart")?;
        Ok(Fill::Hatching {
            color,
            step,
            origin,
            angle,
        })
    }

    fn tiles(&self, t: &Inst) -> Result<Fill, GeomError> {
        let r = &self.r;
        let p = r.attr(t, "TilingPattern");
        let pattern = match reference(p) {
            Some(id) => {
                let f = r.inst(id)?;
                let a = self
                    .repeat_vector(&f, "RepeatFactor")?
                    .ok_or_else(|| GeomError::at(t.id, "the tiling pattern is missing"))?;
                let b = match r.attr_inst(&f, "SecondRepeatFactor")? {
                    Some(v) => self.vector2(&v)?,
                    None => a.perp(),
                };
                [a, b]
            }
            None => {
                let v = list(p)
                    .iter()
                    .filter_map(reference)
                    .map(|id| r.inst(id).and_then(|v| self.vector2(&v)))
                    .collect::<Result<Vec<_>, _>>()?;
                match v.as_slice() {
                    [a, b, ..] => [*a, *b],
                    [a] => [*a, a.perp()],
                    [] => return Err(GeomError::at(t.id, "the tiling pattern is missing")),
                }
            }
        };
        let scale = number(r.attr(t, "TilingScale"))
            .filter(|s| *s > 0.0 && s.is_finite())
            .unwrap_or(1.0);
        Ok(Fill::Tiles {
            pattern,
            tiles: list(r.attr(t, "Tiles"))
                .iter()
                .filter_map(reference)
                .collect(),
            scale,
        })
    }

    /// The drawing of a representation item placed by `t`: lines, texts,
    /// lights, fill areas, and the meshes of other items when `meshes`.
    pub(crate) fn draw(
        &self,
        inst: &Inst,
        t: &Transform,
        parent: &DrawStyle,
        meshes: bool,
        depth: u32,
        out: &mut Drawing,
    ) -> Result<(), GeomError> {
        if depth > 32 {
            return Err(GeomError::at(
                inst.id,
                "representation items are nested too deeply",
            ));
        }
        let r = &self.r;
        let style = match self.styled_item_of(inst.id) {
            Some(si) if si != inst.id => match r.inst(si) {
                Ok(si) => self.draw_style(&si).over(parent),
                Err(_) => parent.clone(),
            },
            _ => parent.clone(),
        };
        let each =
            |items: Vec<std::rc::Rc<Inst>>, t: &Transform, style: &DrawStyle, out: &mut Drawing| {
                for it in items {
                    if let Err(e) = self.draw(&it, t, style, meshes, depth + 1, out) {
                        out.errors.push(e);
                    }
                }
            };
        if r.is(inst, "IfcMappedItem") {
            let source = r.need_inst(inst, "MappingSource")?;
            let origin = self.axis_placement(&*r.need_inst(&source, "MappingOrigin")?)?;
            let target = self.transformation_operator(&*r.need_inst(inst, "MappingTarget")?)?;
            let t2 = t.then_after(&target.then_after(&origin));
            let rep = r.need_inst(&source, "MappedRepresentation")?;
            each(r.insts(&rep, "Items")?, &t2, &style, out);
            return Ok(());
        }
        if r.is(inst, "IfcStyledItem") {
            // IFC2x3 annotation occurrences are items of representations.
            let mut style = self.draw_style(inst).over(&style);
            if let Some(p) = r.attr_inst(inst, "FillStyleTarget")? {
                style.target = Some(self.point(&p)?.xy());
            }
            if let Some(it) = r.attr_inst(inst, "Item")? {
                each(vec![it], t, &style, out);
            }
            return Ok(());
        }
        if r.is(inst, "IfcDraughtingCallout") {
            each(r.insts(inst, "Contents")?, t, &style, out);
            return Ok(());
        }
        if r.is(inst, "IfcFillAreaStyleTileSymbolWithStyle") {
            if let Some(s) = r.attr_inst(inst, "Symbol")? {
                each(vec![s], t, &style, out);
            }
            return Ok(());
        }
        if r.is(inst, "IfcAnnotationFillArea") {
            return self.fill_area(inst, t, &style, depth, out);
        }
        if r.is(inst, "IfcAnnotationSurface") {
            let it = r.need_inst(inst, "Item")?;
            let color = self.item_color(inst.id);
            for mut p in self.item_depth(&it, depth + 1)? {
                p.mesh.transform(t);
                p.color = p.color.or(color);
                out.pieces.push(p);
            }
            return Ok(());
        }
        if r.is(inst, "IfcTextLiteral") {
            return self.text_literal(inst, t, &style, out);
        }
        if r.is(inst, "IfcDefinedSymbol") {
            return self.symbol(inst, t, &style, out);
        }
        if r.is(inst, "IfcLightSource") {
            return self.light(inst, t, out);
        }
        if r.is(inst, "IfcCurve") {
            return self.line(inst, t, &style, out);
        }
        if r.is(inst, "IfcPlanarBox") {
            // A rectangle from its placement's origin.
            let place = t.then_after(&self.axis_placement(&*r.need_inst(inst, "Placement")?)?);
            let s = self.units.length;
            let (w, h) = (
                r.need_f64(inst, "SizeInX")? * s,
                r.need_f64(inst, "SizeInY")? * s,
            );
            let corners = [v2(0.0, 0.0), v2(w, 0.0), v2(w, h), v2(0.0, h), v2(0.0, 0.0)];
            out.lines.push(Line {
                item: inst.id,
                color: style.curve,
                points: corners.iter().map(|p| place.point(p.to3(0.0))).collect(),
            });
            return Ok(());
        }
        if r.is(inst, "IfcGeometricSet") {
            for e in r.insts(inst, "Elements")? {
                if r.is(&e, "IfcCurve")
                    && let Err(err) = self.line(&e, t, &style, out)
                {
                    out.errors.push(err);
                }
            }
        }
        if meshes
            && !r.is(inst, "IfcPoint")
            && !r.is(inst, "IfcDirection")
            && !r.is(inst, "IfcVector")
            && !r.is(inst, "IfcPlacement")
            && !r.is(inst, "IfcPlanarExtent")
        {
            for mut p in self.item_depth(inst, depth)? {
                p.mesh.transform(t);
                out.pieces.push(p);
            }
        }
        Ok(())
    }

    fn line(
        &self,
        inst: &Inst,
        t: &Transform,
        style: &DrawStyle,
        out: &mut Drawing,
    ) -> Result<(), GeomError> {
        let c = self.curve(inst)?;
        let points: Vec<Vec3> = c
            .points(&self.tol())
            .into_iter()
            .map(|p| t.point(p))
            .collect();
        if points.len() < 2 || points.iter().any(|p| !p.is_finite()) {
            return Ok(());
        }
        let color = style.curve.or_else(|| self.item_color(inst.id));
        out.lines.push(Line {
            item: inst.id,
            color,
            points,
        });
        Ok(())
    }

    fn fill_area(
        &self,
        inst: &Inst,
        t: &Transform,
        style: &DrawStyle,
        depth: u32,
        out: &mut Drawing,
    ) -> Result<(), GeomError> {
        let r = &self.r;
        let tol = self.tol();
        let ring = |c: &Inst| -> Result<Vec<Vec3>, GeomError> {
            let mut p = self.curve(c)?.points(&tol);
            if p.len() > 1 && (p[0] - p[p.len() - 1]).length() < 1e-9 {
                p.pop();
            }
            Ok(p)
        };
        let outer = ring(&*r.need_inst(inst, "OuterBoundary")?)?;
        if outer.len() < 3 {
            return Err(GeomError::at(inst.id, "the fill area has no area"));
        }
        let mut holes = Vec::new();
        for h in r.insts(inst, "InnerBoundaries")? {
            let h = ring(&h)?;
            if h.len() >= 3 {
                holes.push(h);
            }
        }
        let place = |p: &Vec<Vec3>| p.iter().map(|q| t.point(*q)).collect::<Vec<_>>();
        let (outer3, holes3) = (place(&outer), holes.iter().map(place).collect::<Vec<_>>());
        let fill = |c: Option<Color>, out: &mut Drawing| {
            let mut mesh = Mesh::default();
            if mesh.add_polygon(&outer3, &holes3) {
                out.pieces.push(Piece {
                    mesh,
                    color: c,
                    texture: None,
                    item: inst.id,
                });
            } else {
                out.errors.push(GeomError::at(
                    inst.id,
                    "the fill area could not be triangulated",
                ));
            }
        };
        // Unstyled: filled. Styled: its colour, hatching and tiles, and the
        // boundary drawn with the curve style.
        if !style.fill_style && style.curve.is_none() {
            fill(self.item_color(inst.id), out);
        }
        let boundary = |pts: &Vec<Vec3>| {
            let mut p = pts.clone();
            p.push(pts[0]);
            p
        };
        if style.curve.is_some() {
            for b in std::iter::once(&outer3).chain(holes3.iter()) {
                out.lines.push(Line {
                    item: inst.id,
                    color: style.curve,
                    points: boundary(b),
                });
            }
        }
        if style.fills.is_empty() {
            return Ok(());
        }
        let frame = Frame::of(&outer);
        let rings: Vec<Vec<Vec2>> = std::iter::once(&outer)
            .chain(holes.iter())
            .map(|p| p.iter().map(|q| frame.to2(*q)).collect())
            .collect();
        let target = style.target.unwrap_or(Vec2::ZERO);
        let mut coloured = false;
        for f in &style.fills {
            match f {
                Fill::Colour(c) => {
                    if !coloured {
                        fill(Some(*c), out);
                        coloured = true;
                    }
                }
                Fill::Hatching {
                    color,
                    step,
                    origin,
                    angle,
                } => match hatch(&rings, *angle, *origin + target, *step) {
                    Ok(segs) => {
                        for [a, b] in segs {
                            out.lines.push(Line {
                                item: inst.id,
                                color: color.or(style.curve),
                                points: vec![t.point(frame.to3(a)), t.point(frame.to3(b))],
                            });
                        }
                    }
                    Err(m) => out.errors.push(GeomError::at(inst.id, m)),
                },
                Fill::Tiles {
                    pattern,
                    tiles,
                    scale,
                } => {
                    if let Err(e) = self.tile(
                        inst.id, &rings, &frame, t, pattern, tiles, *scale, target, style, depth,
                        out,
                    ) {
                        out.errors.push(e);
                    }
                }
            }
        }
        Ok(())
    }

    /// Tiles repeated over the fill area, clipped to it.
    #[allow(clippy::too_many_arguments)]
    fn tile(
        &self,
        item: u64,
        rings: &[Vec<Vec2>],
        frame: &Frame,
        t: &Transform,
        pattern: &[Vec2; 2],
        tiles: &[u64],
        scale: f64,
        origin: Vec2,
        style: &DrawStyle,
        depth: u32,
        out: &mut Drawing,
    ) -> Result<(), GeomError> {
        let [a, b] = *pattern;
        let det = a.cross(b);
        if !det.is_finite() || det.abs() <= 1e-12 {
            return Err(GeomError::at(item, "the tiling pattern is degenerate"));
        }
        // The tile drawing, in the pattern's coordinates.
        let mut d = Drawing::default();
        for id in tiles {
            let tile = self.r.inst(*id)?;
            self.draw(
                &tile,
                &Transform::scale(scale, scale, scale),
                style,
                false,
                depth + 1,
                &mut d,
            )?;
        }
        let polylines: Vec<(Option<Color>, Vec<Vec2>)> = d
            .lines
            .into_iter()
            .map(|l| (l.color, l.points.iter().map(|p| p.xy()).collect()))
            .collect();
        if polylines.is_empty() {
            return Ok(());
        }
        let lattice = |p: Vec2| {
            let q = p - origin;
            v2(q.cross(b) / det, a.cross(q) / det)
        };
        let (mut lo, mut hi) = (
            v2(f64::INFINITY, f64::INFINITY),
            v2(f64::NEG_INFINITY, f64::NEG_INFINITY),
        );
        for p in rings.iter().flatten() {
            let q = lattice(*p);
            lo = v2(lo.x.min(q.x), lo.y.min(q.y));
            hi = v2(hi.x.max(q.x), hi.y.max(q.y));
        }
        let (mut tlo, mut thi) = (v2(0.0, 0.0), v2(0.0, 0.0));
        for (_, l) in &polylines {
            for p in l {
                let q = v2(p.cross(b) / det, a.cross(*p) / det);
                tlo = v2(tlo.x.min(q.x), tlo.y.min(q.y));
                thi = v2(thi.x.max(q.x), thi.y.max(q.y));
            }
        }
        let i0 = (lo.x - thi.x).floor();
        let i1 = (hi.x - tlo.x).ceil();
        let j0 = (lo.y - thi.y).floor();
        let j1 = (hi.y - tlo.y).ceil();
        if ![i0, i1, j0, j1].iter().all(|v| v.is_finite()) {
            return Ok(());
        }
        let n = (i1 - i0 + 1.0) * (j1 - j0 + 1.0);
        if n > MAX_TILES as f64 {
            return Err(GeomError::at(
                item,
                format!("the tiling would need {n} tiles: not drawn"),
            ));
        }
        let (i0, i1, j0, j1) = (i0 as i64, i1 as i64, j0 as i64, j1 as i64);
        for i in i0..=i1 {
            for j in j0..=j1 {
                let off = origin + a * i as f64 + b * j as f64;
                for (c, l) in &polylines {
                    let moved: Vec<Vec2> = l.iter().map(|p| *p + off).collect();
                    for run in clip_polyline(rings, &moved) {
                        out.lines.push(Line {
                            item,
                            color: c.or(style.curve),
                            points: run.iter().map(|p| t.point(frame.to3(*p))).collect(),
                        });
                    }
                }
            }
        }
        Ok(())
    }

    fn text_literal(
        &self,
        inst: &Inst,
        t: &Transform,
        style: &DrawStyle,
        out: &mut Drawing,
    ) -> Result<(), GeomError> {
        let r = &self.r;
        let literal = text(r.attr(inst, "Literal")).unwrap_or("").to_string();
        let place = self.axis_placement(&*r.need_inst(inst, "Placement")?)?;
        let path = match item(r.attr(inst, "Path")) {
            Some("LEFT") => TextPath::Left,
            Some("UP") => TextPath::Up,
            Some("DOWN") => TextPath::Down,
            _ => TextPath::Right,
        };
        let (extent, alignment) = if r.is(inst, "IfcTextLiteralWithExtent") {
            let e = r.need_inst(inst, "Extent")?;
            let s = self.units.length;
            let w = r.need_f64(&e, "SizeInX")? * s;
            let h = r.need_f64(&e, "SizeInY")? * s;
            (
                (w.is_finite() && h.is_finite()).then_some([w, h]),
                text(r.attr(inst, "BoxAlignment")).map(str::to_string),
            )
        } else {
            (None, None)
        };
        let placed = t.then_after(&place);
        let scale = mean_scale(&placed);
        out.texts.push(Text {
            item: inst.id,
            color: style.text.or(style.curve),
            literal,
            placement: orthonormal(&placed),
            path,
            extent: extent.map(|[w, h]| [w * scale, h * scale]),
            alignment,
            font: style.font.clone(),
            size: style.size.map(|s| s * scale),
        });
        Ok(())
    }

    fn symbol(
        &self,
        inst: &Inst,
        t: &Transform,
        style: &DrawStyle,
        out: &mut Drawing,
    ) -> Result<(), GeomError> {
        let r = &self.r;
        let target = self.transformation_operator(&*r.need_inst(inst, "Target")?)?;
        let def = r.need_inst(inst, "Definition")?;
        if !r.is(&def, "IfcPreDefinedSymbol") {
            // An externally defined symbol: nothing to draw from the file.
            return Ok(());
        }
        let name = text(r.attr(&def, "Name"))
            .unwrap_or("")
            .to_ascii_lowercase();
        let u = self.units.length;
        let place = t.then_after(&target).then_after(&Transform::scale(u, u, u));
        let color = style.symbol.or(style.curve);
        let (lines, filled, glyph) = predefined_symbol(&name);
        for l in lines {
            out.lines.push(Line {
                item: inst.id,
                color,
                points: l.iter().map(|p| place.point(p.to3(0.0))).collect(),
            });
        }
        if let Some(f) = filled {
            let mut mesh = Mesh::default();
            let ring: Vec<Vec3> = f.iter().map(|p| place.point(p.to3(0.0))).collect();
            if mesh.add_polygon(&ring, &[]) {
                out.pieces.push(Piece {
                    mesh,
                    color,
                    texture: None,
                    item: inst.id,
                });
            }
        }
        if let Some(g) = glyph {
            out.texts.push(Text {
                item: inst.id,
                color: style.text.or(color),
                literal: g.to_string(),
                placement: orthonormal(&place),
                path: TextPath::Right,
                extent: None,
                alignment: Some("center".into()),
                font: style.font.clone(),
                size: Some(mean_scale(&place)),
            });
        }
        Ok(())
    }

    fn light(&self, inst: &Inst, t: &Transform, out: &mut Drawing) -> Result<(), GeomError> {
        let r = &self.r;
        let kind = if r.is(inst, "IfcLightSourceSpot") {
            LightKind::Spot
        } else if r.is(inst, "IfcLightSourcePositional") {
            LightKind::Positional
        } else if r.is(inst, "IfcLightSourceDirectional") {
            LightKind::Directional
        } else if r.is(inst, "IfcLightSourceGoniometric") {
            LightKind::Goniometric
        } else {
            LightKind::Ambient
        };
        let len = self.units.length;
        let angle = self.units.angle;
        let ratio = |n: &str| r.opt_f64(inst, n).filter(|v| v.is_finite());
        let mut position = Vec3::ZERO;
        let mut direction = v3(0.0, 0.0, -1.0);
        match kind {
            LightKind::Positional | LightKind::Spot => {
                position = self.point(&*r.need_inst(inst, "Position")?)?;
            }
            LightKind::Goniometric => {
                let p = self.axis_placement(&*r.need_inst(inst, "Position")?)?;
                position = p.t;
                direction = -p.z;
            }
            _ => {}
        }
        if matches!(kind, LightKind::Directional | LightKind::Spot) {
            direction = self.direction(&*r.need_inst(inst, "Orientation")?)?;
        }
        out.lights.push(Light {
            item: inst.id,
            kind,
            name: text(r.attr(inst, "Name")).unwrap_or("").to_string(),
            color: self.colour_attr(inst, "LightColour").unwrap_or(Color {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            }),
            intensity: ratio("Intensity"),
            ambient_intensity: ratio("AmbientIntensity"),
            position: t.point(position),
            direction: t
                .vector(direction)
                .normalized()
                .unwrap_or(v3(0.0, 0.0, -1.0)),
            radius: ratio("Radius").map(|v| v * len * mean_scale(t)),
            attenuation: [
                ratio("ConstantAttenuation").unwrap_or(0.0),
                ratio("DistanceAttenuation").unwrap_or(0.0),
                ratio("QuadricAttenuation").unwrap_or(0.0),
            ],
            spread_angle: ratio("SpreadAngle").map(|a| a * angle),
            beam_width_angle: ratio("BeamWidthAngle").map(|a| a * angle),
            concentration: ratio("ConcentrationExponent"),
            luminous_flux: ratio("LuminousFlux"),
            colour_temperature: ratio("ColourTemperature"),
        });
        Ok(())
    }

    /// The axes of a grid without lines of their own, and their tags.
    pub(crate) fn grid_axes(&self, grid: &Inst, lines: bool, tags: bool, out: &mut Drawing) {
        let r = &self.r;
        for set in ["UAxes", "VAxes", "WAxes"] {
            let Ok(axes) = r.insts(grid, set) else {
                continue;
            };
            for axis in axes {
                let Some(c) = reference(r.attr(&axis, "AxisCurve")) else {
                    continue;
                };
                let pts = match r.inst(c).and_then(|c| self.curve(&c)) {
                    Ok(c) => c.points(&self.tol()),
                    Err(e) => {
                        out.errors.push(e);
                        continue;
                    }
                };
                if pts.len() < 2 || pts.iter().any(|p| !p.is_finite()) {
                    continue;
                }
                if tags && let Some(tag) = text(r.attr(&axis, "AxisTag")) {
                    out.texts.push(Text {
                        item: axis.id,
                        color: None,
                        literal: tag.to_string(),
                        placement: Transform::translation(pts[0]),
                        path: TextPath::Right,
                        extent: None,
                        alignment: Some("center".into()),
                        font: None,
                        size: None,
                    });
                }
                if lines {
                    out.lines.push(Line {
                        item: axis.id,
                        color: None,
                        points: pts,
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(h: f64) -> Vec<Vec2> {
        vec![v2(-h, -h), v2(h, -h), v2(h, h), v2(-h, h)]
    }

    #[test]
    fn hatch_lines_fill_a_square_with_a_hole() {
        let rings = vec![square(1.0), square(0.5)];
        let segs = hatch(&rings, 0.0, Vec2::ZERO, v2(0.0, 0.25)).unwrap();
        // y = -1..1 by 0.25: lines through the hole are cut in two.
        let total: f64 = segs.iter().map(|[a, b]| (*b - *a).length()).sum();
        let expect = 2.0 * 2.0 / 0.25 - 1.0 * 1.0 / 0.25;
        assert!((total - expect).abs() < 1.0, "{total} {expect}");
        assert!(segs.iter().all(|[a, b]| inside(&rings, a.lerp(*b, 0.5))));
    }

    #[test]
    fn dense_hatching_is_refused() {
        assert!(hatch(&[square(1000.0)], 0.3, Vec2::ZERO, v2(0.0, 1e-3)).is_err());
        assert!(hatch(&[square(1.0)], 0.0, Vec2::ZERO, v2(1.0, 0.0)).is_err());
    }

    #[test]
    fn polylines_are_clipped() {
        let runs = clip_polyline(&[square(1.0)], &[v2(-2.0, 0.0), v2(2.0, 0.0), v2(2.0, 0.5)]);
        assert_eq!(runs.len(), 1);
        assert!((runs[0][0].x + 1.0).abs() < 1e-12 && (runs[0][1].x - 1.0).abs() < 1e-12);
    }
}
