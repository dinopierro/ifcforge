// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The geometry section of the check report: the body of every product
//! meshed, with what could not be converted, what is doubtful in the
//! result (open meshes, no or negative volume) and what the engine
//! repaired. A product at a time: nothing is kept but the counts and the
//! first findings.

use std::collections::HashMap;

use ifcforge_check::{GeometryIssue, GeometryReport, GeometryTotal, Status};

use crate::access::text;
use crate::{Engine, RepairKind};

/// Volumes below this (cubic metres, a cubic millimetre) are none.
const NO_VOLUME: f64 = 1e-9;

/// A kind of finding that is not a repair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Finding {
    NotConverted,
    Empty,
    OpenMesh,
    NoVolume,
    NegativeVolume,
    Repair(RepairKind),
}

impl Finding {
    fn kind(self) -> &'static str {
        match self {
            Finding::NotConverted => "not-converted",
            Finding::Empty => "empty",
            Finding::OpenMesh => "open-mesh",
            Finding::NoVolume => "no-volume",
            Finding::NegativeVolume => "negative-volume",
            Finding::Repair(r) => r.name(),
        }
    }

    fn severity(self) -> &'static str {
        match self {
            Finding::NotConverted => "error",
            Finding::Repair(RepairKind::CutAway) => "warning",
            Finding::Repair(_) => "repair",
            _ => "warning",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Finding::NotConverted => "body items that could not be converted",
            Finding::Empty => "body items giving no triangles",
            Finding::OpenMesh => "solids whose mesh is not closed (open edges)",
            Finding::NoVolume => "closed solids with no volume",
            Finding::NegativeVolume => "closed solids facing inward (negative volume)",
            Finding::Repair(r) => r.description(),
        }
    }
}

impl Engine<'_> {
    /// Meshes the body of every product and gives the geometry section of
    /// the report, listing at most `max_items` findings; `progress` is
    /// told the products done and their number.
    pub fn quality(&self, max_items: usize, progress: &mut dyn FnMut(u64, u64)) -> GeometryReport {
        let ids = self.products();
        let total = ids.len() as u64;
        let mut g = GeometryReport {
            products: total,
            ..GeometryReport::default()
        };
        // Per finding: products, count.
        let mut totals: HashMap<Finding, (u64, u64)> = HashMap::new();
        for (k, &id) in ids.iter().enumerate() {
            progress(k as u64, total);
            let mut found: Vec<(Finding, Option<u64>, u64, String)> = Vec::new();
            match self.product_shape(id) {
                Ok(None) => continue,
                // Lines, texts and lights only: nothing to mesh.
                Ok(Some(shape)) if shape.pieces.is_empty() && shape.errors.is_empty() => continue,
                Ok(Some(shape)) => {
                    g.with_body += 1;
                    let tris: usize = shape.pieces.iter().map(|p| p.mesh.triangles.len()).sum();
                    g.triangles += tris as u64;
                    if shape.errors.is_empty() {
                        g.converted += 1;
                    } else if tris > 0 {
                        g.partly += 1;
                    } else {
                        g.failed += 1;
                    }
                    for e in &shape.errors {
                        found.push((Finding::NotConverted, e.instance, 1, e.message.clone()));
                    }
                    for p in &shape.pieces {
                        if p.mesh.triangles.is_empty() {
                            let cut = shape
                                .repairs
                                .iter()
                                .any(|r| r.kind == RepairKind::CutAway && r.instance == p.item);
                            if !cut {
                                found.push((Finding::Empty, Some(p.item), 1, String::new()));
                            }
                            continue;
                        }
                        if !self.expects_closed(p.item) {
                            continue;
                        }
                        let open = p.mesh.open_edge_count();
                        if open > 0 {
                            found.push((
                                Finding::OpenMesh,
                                Some(p.item),
                                open as u64,
                                format!("{open} open edges"),
                            ));
                            continue;
                        }
                        let v = p.mesh.volume();
                        if v.abs() < NO_VOLUME {
                            found.push((
                                Finding::NoVolume,
                                Some(p.item),
                                1,
                                format!("volume {v:.3e} m³"),
                            ));
                        } else if v < 0.0 {
                            found.push((
                                Finding::NegativeVolume,
                                Some(p.item),
                                1,
                                format!("volume {v:.6} m³"),
                            ));
                        }
                    }
                    for r in &shape.repairs {
                        found.push((
                            Finding::Repair(r.kind),
                            Some(r.instance),
                            r.count as u64,
                            String::new(),
                        ));
                    }
                }
                Err(e) => {
                    g.with_body += 1;
                    g.failed += 1;
                    found.push((Finding::NotConverted, e.instance, 1, e.message));
                }
            }
            if found.is_empty() {
                continue;
            }
            let mut kinds: Vec<Finding> = found.iter().map(|f| f.0).collect();
            kinds.sort_unstable();
            kinds.dedup();
            g.findings += found.len() as u64;
            for f in &found {
                totals.entry(f.0).or_default().1 += f.2;
            }
            for f in kinds {
                totals.entry(f).or_default().0 += 1;
            }
            let room = max_items.saturating_sub(g.issues.len());
            if room == 0 {
                continue;
            }
            let (entity, global_id, name) = self.product_names(id);
            for (f, instance, count, detail) in found.into_iter().take(room) {
                g.issues.push(GeometryIssue {
                    product: id,
                    entity: entity.clone(),
                    global_id: global_id.clone(),
                    name: name.clone(),
                    kind: f.kind().into(),
                    severity: f.severity().into(),
                    instance,
                    count,
                    detail,
                });
            }
        }
        progress(total, total);
        let mut t: Vec<(Finding, (u64, u64))> = totals.into_iter().collect();
        t.sort_unstable_by_key(|x| x.0);
        g.totals = t
            .into_iter()
            .map(|(f, (products, count))| GeometryTotal {
                kind: f.kind().into(),
                severity: f.severity().into(),
                description: f.description().into(),
                products,
                count,
            })
            .collect();
        let has = |sev: &str| g.totals.iter().any(|t| t.severity == sev);
        g.status = if has("error") {
            Status::Failed
        } else if has("warning") {
            Status::Warnings
        } else if g.with_body == 0 {
            Status::NotApplicable
        } else {
            Status::Passed
        };
        g.note = format!(
            "{} of {} products with a body converted whole, {} in part, {} not at all; {} triangles",
            g.converted, g.with_body, g.partly, g.failed, g.triangles
        );
        g
    }

    /// Whether an item describes a closed volume: not a surface, and, for
    /// a face set, one the file says is closed.
    fn expects_closed(&self, item: u64) -> bool {
        let Ok(i) = self.r.inst(item) else {
            return false;
        };
        if self.r.is(&i, "IfcTessellatedFaceSet") {
            return crate::access::boolean(self.r.attr(&i, "Closed")) == Some(true);
        }
        // Fill areas, filled symbols and annotation surfaces are flat.
        let drawing = [
            "IfcAnnotationFillArea",
            "IfcDefinedSymbol",
            "IfcAnnotationSurface",
        ];
        !drawing.iter().any(|e| self.r.is(&i, e)) && !self.is_surface_item(&i)
    }

    /// The entity, GlobalId and Name of a product.
    fn product_names(&self, id: u64) -> (String, String, String) {
        let m = self.r.model;
        let entity = m.entity_name(id).unwrap_or_default();
        let Ok(p) = self.r.inst(id) else {
            return (entity, String::new(), String::new());
        };
        let t = |a: &str| text(self.r.attr(&p, a)).unwrap_or("").to_string();
        (entity, t("GlobalId"), t("Name"))
    }
}
