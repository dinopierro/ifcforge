// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! Alignments: the business logic (layouts and their segments) against
//! the geometry (`thens/alignment.py` and `utils/ifc43x_alignment_validation`
//! of the rules).

use super::{Defs, StepResult, fail, need, none, one, pass};
use crate::ifc::Ifc;
use crate::pattern::Args;
use crate::runner::Ctx;
use crate::val::Val;

pub(super) fn givens(d: &mut Defs) {
    d.select(
        &["An .IfcAlignment. [{additional_prose_matching}]"],
        |ctx, _, a| {
            let mut instances = ctx.ifc.by_type("IfcAlignment", false);
            if a.text("additional_prose_matching")
                == "with business logic and geometric representation"
            {
                let mut kept = Vec::new();
                for i in instances {
                    let al = Alignment::of(ctx.ifc, &Val::Inst(i))?;
                    if al.has_layout && al.has_representation {
                        kept.push(i);
                    }
                }
                instances = kept;
            }
            if instances.is_empty() {
                ctx.applicable = false;
            }
            Ok(instances.into_iter().map(|i| pass(Val::Inst(i))).collect())
        },
    );
}

pub(super) fn thens(d: &mut Defs) {
    d.each(
        &["A representation by .{ifc_rep_criteria}. requires the ^{existence:absence_or_presence}^ of .{logic_entity}. in the business logic"],
        representation_requires,
    );
    d.each(
        &["The representation must have the correct number of segments indicated by the layout"],
        segment_count,
    );
    d.full_stack(
        &["Each segment must have the same geometry type as its corresponding {activation_phrase}"],
        segment_types,
    );
    d.each(
        &["Each segment must have geometric continuity in ^{continuity_type:continuity_type}^"],
        continuity,
    );
    d.each(
        &[".{schema_construct}. must be *equal to* [the calculated linear placement]"],
        linear_placement,
    );
}

fn list(v: Val) -> Vec<Val> {
    match v {
        Val::List(items) => items.to_vec(),
        Val::None => Vec::new(),
        other => vec![other],
    }
}

fn exact(ifc: &Ifc<'_>, v: &Val, entity: &str) -> bool {
    ifc.type_of(v)
        .is_some_and(|t| t.eq_ignore_ascii_case(entity))
}

/// A layout: its instance and the predefined types of its segments.
struct Layout {
    types: Vec<String>,
}

impl Layout {
    fn of(ifc: &Ifc<'_>, elem: &Val, segment: &str) -> Result<Layout, String> {
        let mut types = Vec::new();
        for rel in list(ifc.attr(elem, "IsNestedBy")) {
            for child in list(ifc.attr(&rel, "RelatedObjects")) {
                let dp = ifc.get(&child, "DesignParameters").ok_or_else(|| {
                    format!(
                        "entity instance of type '{}' has no attribute 'DesignParameters'",
                        ifc.type_of(&child).unwrap_or_default()
                    )
                })?;
                if !ifc.is_a(&dp, segment) {
                    return Err(format!(
                        "Alignment segment is a {}",
                        ifc.type_of(&dp).unwrap_or_default()
                    ));
                }
                let ptype = ifc
                    .attr(&dp, "PredefinedType")
                    .as_str()
                    .unwrap_or("")
                    .to_string();
                if segment == "IfcAlignmentHorizontalSegment" {
                    let start = ifc.attr(&dp, "StartPoint");
                    let c = ifc.attr(&start, "Coordinates");
                    if c.as_list().map_or(0, <[Val]>::len) < 2 {
                        return Err("tuple index out of range".into());
                    }
                    let r0 = ifc.attr(&dp, "StartRadiusOfCurvature").as_f64();
                    let r1 = ifc.attr(&dp, "EndRadiusOfCurvature").as_f64();
                    match ptype.as_str() {
                        "CIRCULARARC" => {
                            match r0 {
                                None => return Err(
                                    "'>=' not supported between instances of 'NoneType' and 'int'"
                                        .into(),
                                ),
                                Some(0.0) => return Err("float division by zero".into()),
                                _ => {}
                            }
                        }
                        "CLOTHOID" if r0.is_none() || r1.is_none() => {
                            return Err("bad operand type for abs(): 'NoneType'".into());
                        }
                        _ => {}
                    }
                }
                types.push(ptype);
            }
        }
        Ok(Layout { types })
    }

    /// `expected_segment_geometry_types`: one entry per representation
    /// segment (a Helmert curve takes two).
    fn expected(&self) -> Vec<Expected> {
        let mut out = Vec::new();
        for t in &self.types {
            match expected_type(t) {
                Expected::Multiple(v) => out.extend(v),
                e => out.push(e),
            }
        }
        out
    }

    fn count(&self) -> usize {
        self.types
            .iter()
            .map(|t| if t == "HELMERTCURVE" { 2 } else { 1 })
            .sum()
    }
}

#[derive(Clone, Debug)]
enum Expected {
    Exactly(Option<&'static str>),
    OneOf(&'static [&'static str]),
    Multiple(Vec<Expected>),
}

fn expected_type(t: &str) -> Expected {
    use Expected::*;
    match t {
        "BLOSSCURVE" => Exactly(Some("IFCTHIRDORDERPOLYNOMIALSPIRAL")),
        "CIRCULARARC" => Exactly(Some("IFCCIRCLE")),
        "CLOTHOID" | "LINEARTRANSITION" => Exactly(Some("IFCCLOTHOID")),
        "COSINECURVE" => Exactly(Some("IFCCOSINESPIRAL")),
        "CUBIC" | "PARABOLICARC" => Exactly(Some("IFCPOLYNOMIALCURVE")),
        "HELMERTCURVE" => Multiple(vec![
            Exactly(Some("IFCSECONDORDERPOLYNOMIALSPIRAL")),
            Exactly(Some("IFCSECONDORDERPOLYNOMIALSPIRAL")),
        ]),
        "LINE" => OneOf(&["IFCLINE", "IFCPOLYLINE"]),
        "SINECURVE" => Exactly(Some("IFCSINESPIRAL")),
        "VIENNESEBEND" => Exactly(Some("IFCSEVENTHORDERPOLYNOMIALSPIRAL")),
        "CONSTANTGRADIENT" | "CONSTANTCANT" => Exactly(Some("IFCLINE")),
        _ => Exactly(None),
    }
}

/// `check_segment_geometry_type`.
fn matches(exp: &Expected, obs: Option<&str>) -> bool {
    match exp {
        Expected::OneOf(v) => obs.is_some_and(|o| v.contains(&o)),
        Expected::Exactly(v) => *v == obs,
        Expected::Multiple(opts) => match opts.first() {
            Some(Expected::Exactly(v)) => *v == obs,
            _ => false,
        },
    }
}

fn pretty(exp: &Expected, out: &mut Vec<String>) {
    let s = |v: &Option<&str>| v.map_or("None".to_string(), str::to_string);
    match exp {
        Expected::Exactly(v) => out.push(s(v)),
        Expected::OneOf(v) => out.push(v.join(" or ")),
        Expected::Multiple(opts) => {
            for o in opts {
                if let Expected::Exactly(v) = o {
                    out.push(s(v));
                }
            }
        }
    }
}

/// The segments of a representation curve: the types of their parent
/// curves.
struct RepCurve {
    elem: Val,
    types: Vec<String>,
}

impl RepCurve {
    fn of(ifc: &Ifc<'_>, elem: &Val) -> Result<RepCurve, String> {
        let mut types = Vec::new();
        for seg in list(ifc.attr(elem, "Segments")) {
            // `CurveSegment().from_entity` reads attributes an
            // `IfcCompositeCurveSegment` does not have.
            if !ifc.has_attr(&seg, "Placement") {
                return Err(format!(
                    "entity instance of type '{}' has no attribute 'Placement'",
                    ifc.type_of(&seg).unwrap_or_default()
                ));
            }
            let parent = ifc.attr(&seg, "ParentCurve");
            types.push(
                ifc.type_of(&parent)
                    .ok_or("'NoneType' object has no attribute 'is_a'")?
                    .to_uppercase(),
            );
        }
        Ok(RepCurve {
            elem: elem.clone(),
            types,
        })
    }
}

/// `ifc43.entities.Alignment().from_entity`.
struct Alignment {
    elem: Val,
    horizontal: Option<Layout>,
    vertical: Option<Layout>,
    cant: Option<Layout>,
    has_layout: bool,
    has_representation: bool,
    composite_curve: Option<RepCurve>,
    gradient_curve: Option<RepCurve>,
    segmented_reference_curve: Option<RepCurve>,
}

impl Alignment {
    fn of(ifc: &Ifc<'_>, elem: &Val) -> Result<Alignment, String> {
        let mut a = Alignment {
            elem: elem.clone(),
            horizontal: None,
            vertical: None,
            cant: None,
            has_layout: false,
            has_representation: false,
            composite_curve: None,
            gradient_curve: None,
            segmented_reference_curve: None,
        };
        for rel in list(ifc.attr(elem, "IsNestedBy")) {
            for child in list(ifc.attr(&rel, "RelatedObjects")) {
                if ifc.is_a(&child, "IfcAlignmentHorizontal") {
                    a.horizontal = Some(Layout::of(ifc, &child, "IfcAlignmentHorizontalSegment")?);
                    a.has_layout = true;
                } else if ifc.is_a(&child, "IfcAlignmentVertical") {
                    let v = Layout::of(ifc, &child, "IfcAlignmentVerticalSegment")?;
                    if a.vertical.is_none() {
                        a.vertical = Some(v);
                    }
                    a.has_layout = true;
                } else if ifc.is_a(&child, "IfcAlignmentCant") {
                    a.cant = Some(Layout::of(ifc, &child, "IfcAlignmentCantSegment")?);
                    a.has_layout = true;
                }
            }
        }
        let rep = ifc.attr(elem, "Representation");
        if !rep.is_none() {
            a.has_representation = true;
            for r in list(ifc.attr(&rep, "Representations")) {
                for item in list(ifc.attr(&r, "Items")) {
                    if exact(ifc, &item, "IfcCompositeCurve") {
                        a.composite_curve = Some(RepCurve::of(ifc, &item)?);
                    } else if exact(ifc, &item, "IfcGradientCurve") {
                        a.gradient_curve = Some(RepCurve::of(ifc, &item)?);
                    } else if exact(ifc, &item, "IfcSegmentedReferenceCurve") {
                        let src = RepCurve::of(ifc, &item)?;
                        if a.gradient_curve.is_none() {
                            let base = ifc.attr(&item, "BaseCurve");
                            a.gradient_curve = Some(RepCurve::of(ifc, &base)?);
                        }
                        a.segmented_reference_curve = Some(src);
                    }
                }
            }
        }
        Ok(a)
    }
}

/// `is_3d`.
fn is_3d(ifc: &Ifc<'_>, item: &Val) -> Result<bool, String> {
    let t = ifc.type_of(item).unwrap_or_default().to_uppercase();
    match t.as_str() {
        "IFCCOMPOSITECURVE" => Ok(false),
        "IFCGRADIENTCURVE" | "IFCSEGMENTEDREFERENCECURVE" => Ok(true),
        "IFCPOLYLINE" => match ifc.attr(item, "Dim").as_f64() {
            Some(3.0) => Ok(true),
            Some(2.0) => Ok(false),
            _ => Err("Cartesian points require 2 or 3 dimensions.".into()),
        },
        "IFCINDEXEDPOLYCURVE" => {
            let p = ifc
                .type_of(&ifc.attr(item, "Points"))
                .unwrap_or_default()
                .to_uppercase();
            match p.as_str() {
                "IFCCARTESIANPOINTLIST3D" => Ok(true),
                "IFCCARTESIANPOINTLIST2D" => Ok(false),
                _ => Err(format!("Invalid type '{t}' used for 'Points' attribute")),
            }
        }
        _ => Err(format!(
            "Invalid type '{t}' used for alignment representation."
        )),
    }
}

fn representation_requires(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let ifc = ctx.ifc;
    let al = Alignment::of(ifc, inst)?;
    let items = || -> Vec<(Val, Val)> {
        let rep = ifc.attr(&al.elem, "Representation");
        let mut out = Vec::new();
        for r in list(ifc.attr(&rep, "Representations")) {
            for item in list(ifc.attr(&r, "Items")) {
                out.push((r.clone(), item));
            }
        }
        out
    };
    let logic = a.text("logic_entity");
    let missing = |()| fail(inst.clone(), Some(logic.to_string()), None);
    let mut out = Vec::new();
    match (a.text("ifc_rep_criteria"), a.text("existence"), logic) {
        ("IfcSegmentedReferenceCurve", "presence", "IfcAlignmentCant") => {
            if al.segmented_reference_curve.is_some() && al.cant.is_none() {
                out.push(missing(()));
            }
        }
        ("IfcGradientCurve", "presence", "IfcAlignmentVertical") => {
            if al.gradient_curve.is_some() && al.vertical.is_none() {
                out.push(missing(()));
            }
        }
        ("3D IfcIndexedPolyCurve", "presence", "IfcAlignmentVertical") => {
            for (_, item) in items() {
                if exact(ifc, &item, "IfcIndexedPolyCurve")
                    && is_3d(ifc, &item)?
                    && al.vertical.is_none()
                {
                    out.push(missing(()));
                }
            }
        }
        ("3D IfcPolyline", "presence", "IfcAlignmentVertical") => {
            for (_, item) in items() {
                if exact(ifc, &item, "IfcPolyline") && is_3d(ifc, &item)? && al.vertical.is_none() {
                    out.push(missing(()));
                }
            }
        }
        ("IfcCompositeCurve as Axis", "absence", "IfcAlignmentVertical and IfcAlignmentCant") => {
            for (r, item) in items() {
                if exact(ifc, &item, "IfcCompositeCurve")
                    && ifc.attr(&r, "RepresentationIdentifier").as_str() == Some("Axis")
                    && (al.vertical.is_some() || al.cant.is_some())
                {
                    out.push(fail(
                        inst.clone(),
                        None,
                        Some(logic.split(" and ").collect::<Vec<_>>().join("', '")),
                    ));
                }
            }
        }
        ("IfcGradientCurve", "absence", "IfcAlignmentCant") => {
            for (_, item) in items() {
                if exact(ifc, &item, "IfcGradientCurve") && al.cant.is_some() {
                    out.push(fail(inst.clone(), None, Some(logic.to_string())));
                }
            }
        }
        _ => {}
    }
    Ok(out)
}

fn segment_count(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, _: &Args) -> StepResult {
    let inst = need(inst)?;
    let ifc = ctx.ifc;
    let mut out = Vec::new();
    for rel in list(ifc.attr(inst, "Nests")) {
        let ent = ifc.attr(&rel, "RelatingObject");
        if !exact(ifc, &ent, "IfcAlignment") {
            continue;
        }
        let al = Alignment::of(ifc, &ent)?;
        let t = ifc.type_of(inst).unwrap_or_default();
        let (logic, rep) = match t.as_str() {
            "IfcAlignmentHorizontal" => (&al.horizontal, &al.composite_curve),
            "IfcAlignmentVertical" => (&al.vertical, &al.gradient_curve),
            "IfcAlignmentCant" => (&al.cant, &al.segmented_reference_curve),
            _ => return Err(format!("Invalid type '{t}'.")),
        };
        let expected = logic.as_ref().map(Layout::count);
        let observed = rep.as_ref().map(|r| r.types.len());
        if expected != observed && expected.is_some() && observed.is_some() {
            out.push(fail(
                inst.clone(),
                Some("same count of segments".into()),
                Some(format!(
                    "{} segments in business logic and {} segments in representation",
                    expected.unwrap_or(0),
                    observed.unwrap_or(0)
                )),
            ));
        }
    }
    Ok(out)
}

fn segment_types(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let Some(inst) = inst.filter(|v| !v.is_none()) else {
        return none();
    };
    let ifc = ctx.ifc;
    let Some(activation) = ctx.path.first().cloned().filter(|v| !v.is_none()) else {
        return none();
    };
    let mut inst = inst.clone();
    if exact(ifc, &activation, "IfcAlignment")
        && (exact(ifc, &inst, "IfcSegmentedReferenceCurve")
            || exact(ifc, &inst, "IfcGradientCurve"))
    {
        inst = ifc.attr(&inst, "BaseCurve");
    }
    let layout_of = |e: &Val, seg: &str| Layout::of(ifc, e, seg);
    let (logic, rep): (Option<Layout>, Option<RepCurve>) = match a.text("activation_phrase") {
        "segment in the applicable IfcAlignment layout" => {
            let al = Alignment::of(ifc, &activation)?;
            let t = ifc.type_of(&inst).unwrap_or_default().to_uppercase();
            match t.as_str() {
                "IFCCOMPOSITECURVE" => (al.horizontal, Some(RepCurve::of(ifc, &inst)?)),
                "IFCGRADIENTCURVE" => (al.vertical, Some(RepCurve::of(ifc, &inst)?)),
                "IFCSEGMENTEDREFERENCECURVE" => (al.cant, Some(RepCurve::of(ifc, &inst)?)),
                _ => (None, None),
            }
        }
        "segment in the horizontal layout" => (
            Some(layout_of(&activation, "IfcAlignmentHorizontalSegment")?),
            Some(RepCurve::of(ifc, &inst)?),
        ),
        "segment in the vertical layout" => (
            Some(layout_of(&activation, "IfcAlignmentVerticalSegment")?),
            Some(RepCurve::of(ifc, &inst)?),
        ),
        "segment in the cant layout" => (
            Some(layout_of(&activation, "IfcAlignmentCantSegment")?),
            Some(RepCurve::of(ifc, &inst)?),
        ),
        "alignment segment" => return single_segment(ctx, &activation, &inst),
        _ => (None, None),
    };
    let (Some(logic), Some(rep)) = (logic, rep) else {
        return none();
    };
    let exp = logic.expected();
    let valid = exp.len() == rep.types.len()
        && exp.iter().zip(&rep.types).all(|(e, o)| matches(e, Some(o)));
    if valid {
        return none();
    }
    let mut p = Vec::new();
    for e in &exp {
        pretty(e, &mut p);
    }
    one(fail(
        rep.elem.clone(),
        Some(p.join(", ")),
        Some(rep.types.join(", ")),
    ))
}

/// A single alignment segment against its curve segment.
fn single_segment(ctx: &Ctx<'_, '_>, activation: &Val, inst: &Val) -> StepResult {
    let ifc = ctx.ifc;
    let dp = ifc.attr(activation, "DesignParameters");
    let exp = expected_type(ifc.attr(&dp, "PredefinedType").as_str().unwrap_or(""));
    if ifc.attr(activation, "Representation").is_none() {
        return Err("'NoneType' object has no attribute 'Representations'".into());
    }
    if !ifc.has_attr(inst, "Placement") {
        return Err(format!(
            "entity instance of type '{}' has no attribute 'Placement'",
            ifc.type_of(inst).unwrap_or_default()
        ));
    }
    let parent = ifc.attr(inst, "ParentCurve");
    let obs = ifc
        .type_of(&parent)
        .ok_or("'NoneType' object has no attribute 'is_a'")?
        .to_uppercase();
    if matches(&exp, Some(&obs)) {
        return none();
    }
    let mut p = Vec::new();
    pretty(&exp, &mut p);
    one(fail(inst.clone(), Some(p.concat()), Some(obs)))
}

/// The frames at the start and at the end of a curve segment, as the
/// engine evaluates it in the space of its curve (metres).
fn segment_ends(
    ifc: &Ifc<'_>,
    seg: &Val,
) -> Result<(ifcforge_geometry::Transform, ifcforge_geometry::Transform), String> {
    let id = seg.as_inst().ok_or("the segment is not an instance")?;
    let engine = ifc.engine();
    let inst = engine.reader().inst(id).map_err(|e| e.to_string())?;
    match engine.curve(&inst).map_err(|e| e.to_string())? {
        ifcforge_geometry::Curve::Sampled(frames) => match (frames.first(), frames.last()) {
            (Some(a), Some(b)) => Ok((a.1, b.1)),
            _ => Err("the segment has no length".into()),
        },
        _ => Err("the segment is not a curve segment".into()),
    }
}

const POSITION_CODES: &[&str] = &[
    "CONTINUOUS",
    "CONTSAMEGRADIENT",
    "CONTSAMEGRADIENTSAMECURVATURE",
];
const TANGENCY_CODES: &[&str] = &["CONTSAMEGRADIENT", "CONTSAMEGRADIENTSAMECURVATURE"];

/// "Each segment must have geometric continuity in position / tangency /
/// gradient": the end of each segment against the start of the next, in
/// the units of the file, within the precision of the context.
fn continuity(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let ifc = ctx.ifc;
    let mut kind = a.text("continuity_type").to_lowercase();
    if kind.contains("gradient") {
        kind = "gradient".into();
    }
    let scale = ifc.length_unit();
    let mut out = Vec::new();
    for pair in inst.as_list().ok_or("the values are not pairs")? {
        let (current, following) = match pair.as_list() {
            Some([c, f]) => (c, f),
            _ => return Err("not enough values to unpack (expected 2)".into()),
        };
        let precision = super::topology::precision(ctx, current, false);
        let (_, end) = segment_ends(ifc, current)?;
        let (start, _) = segment_ends(ifc, following)?;
        let transition = ifc.attr(current, "Transition");
        let transition = transition.as_str().unwrap_or("");
        let (expected, observed) = if kind == "position" && POSITION_CODES.contains(&transition) {
            let (dx, dy) = ((end.t.x - start.t.x) / scale, (end.t.y - start.t.y) / scale);
            (precision, (dx * dx + dy * dy).sqrt())
        } else if kind == "tangency" && TANGENCY_CODES.contains(&transition) {
            let length = match ifc.attr(current, "SegmentLength") {
                Val::Typed(_, v) => v.as_f64().ok_or("the segment length is not a number")?,
                _ => return Err("the segment length has no attribute 'wrappedValue'".into()),
            };
            let d0 = end.x.y.atan2(end.x.x);
            let d1 = start.x.y.atan2(start.x.x);
            (precision.atan2(length), (d1 - d0).abs())
        } else if kind == "gradient" && TANGENCY_CODES.contains(&transition) {
            // The rules never compute the gradient at the start of the
            // following segment.
            return Err("unsupported operand type(s) for -: 'NoneType' and 'float'".into());
        } else {
            return Ok(out);
        };
        if observed.abs() > expected {
            out.push(fail(
                current.clone(),
                Some(format!("max deviation in {kind}: {expected}")),
                Some(format!("calculated deviation in {kind}: {observed}")),
            ));
        }
    }
    Ok(out)
}

/// "CartesianPosition must be equal to the calculated linear placement",
/// in metres within 0.1 mm, in the plane.
fn linear_placement(ctx: &mut Ctx<'_, '_>, inst: Option<&Val>, a: &Args) -> StepResult {
    let inst = need(inst)?;
    let ifc = ctx.ifc;
    let construct = a.text("schema_construct");
    let value = ifc
        .get(inst, construct)
        .ok_or_else(|| format!("the instance has no attribute '{construct}'"))?;
    if value.is_none() {
        return one(fail(
            inst.clone(),
            Some(format!("A value for {construct}")),
            Some("None".into()),
        ));
    }
    let engine = ifc.engine();
    let inst_of = |v: &Val| -> Result<_, String> {
        engine
            .reader()
            .inst(v.as_inst().ok_or("the value is not an instance")?)
            .map_err(|e| e.to_string())
    };
    let cartesian = engine
        .axis_placement(&*inst_of(&value)?)
        .map_err(|e| e.to_string())?;
    let relative = engine
        .axis_placement(&*inst_of(&ifc.attr(inst, "RelativePlacement"))?)
        .map_err(|e| e.to_string())?;
    let rel_to = ifc.attr(inst, "PlacementRelTo");
    let parent = match rel_to.as_inst() {
        Some(p) => Some(engine.object_placement(p).map_err(|e| e.to_string())?),
        None => None,
    };
    let linear = match &parent {
        Some(p) => p.then_after(&relative),
        None => relative,
    };
    let (mut xc, mut yc) = (cartesian.t.x, cartesian.t.y);
    if let Some(p) = parent {
        xc += p.t.x;
        yc += p.t.y;
    }
    if (xc - linear.t.x).abs() <= 1e-4 && (yc - linear.t.y).abs() <= 1e-4 {
        none()
    } else {
        one(fail(
            inst.clone(),
            Some(format!("position [{:.4}, {:.4}]", linear.t.x, linear.t.y)),
            Some(format!("position [{xc:.4}, {yc:.4}]")),
        ))
    }
}
