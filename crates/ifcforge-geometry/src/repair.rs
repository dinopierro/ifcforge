// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The repairs the engine makes to geometry as written, noted per product
//! so that a report can list them: the meshes are right, but the file is
//! not quite.

use std::cell::{Cell, RefCell};

/// A kind of repair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RepairKind {
    /// Corners of faces written a little apart were joined (gaps and
    /// cracks closed within the precision).
    GapsClosed,
    /// Faces written twice were kept once.
    DuplicateFacesDropped,
    /// Faces written against the sense of their neighbours were turned.
    FacesFlipped,
    /// A closed shell written facing inward was turned outward.
    ShellTurnedOutward,
    /// Flat holes of a closed shell (missing faces) were filled.
    HolesFilled,
    /// A Boolean cutter written a little off the faces it is flush with
    /// was moved on to them.
    CutterSnapped,
    /// An opening matching a hole the element already has was not cut.
    OpeningLeftOut,
    /// Openings took the whole of an item away (not a repair: the file
    /// may mean it, or place its openings wrong).
    CutAway,
}

impl RepairKind {
    /// A stable name, for reports.
    pub fn name(self) -> &'static str {
        match self {
            RepairKind::GapsClosed => "gaps-closed",
            RepairKind::DuplicateFacesDropped => "duplicate-faces-dropped",
            RepairKind::FacesFlipped => "faces-flipped",
            RepairKind::ShellTurnedOutward => "shell-turned-outward",
            RepairKind::HolesFilled => "holes-filled",
            RepairKind::CutterSnapped => "cutter-snapped",
            RepairKind::OpeningLeftOut => "opening-left-out",
            RepairKind::CutAway => "cut-away",
        }
    }

    /// What was done, in words.
    pub fn description(self) -> &'static str {
        match self {
            RepairKind::GapsClosed => "corners written a little apart joined (gaps closed)",
            RepairKind::DuplicateFacesDropped => "faces written twice kept once",
            RepairKind::FacesFlipped => "faces written against their neighbours turned",
            RepairKind::ShellTurnedOutward => "closed shell written facing inward turned outward",
            RepairKind::HolesFilled => "flat holes of a closed shell filled",
            RepairKind::CutterSnapped => "Boolean cutter moved on to the faces it is flush with",
            RepairKind::OpeningLeftOut => {
                "opening not cut: it matches a hole the element already has"
            }
            RepairKind::CutAway => "body items the openings take away whole",
        }
    }
}

/// A repair to one instance: how many corners, faces or holes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Repair {
    pub kind: RepairKind,
    /// The representation item (or opening) repaired.
    pub instance: u64,
    pub count: usize,
}

/// Repairs noted for one product at most (the counts still add up).
const LIMIT: usize = 256;

thread_local! {
    static LOG: RefCell<Vec<Repair>> = const { RefCell::new(Vec::new()) };
    static ITEM: Cell<u64> = const { Cell::new(0) };
}

/// Notes `count` repairs of a kind to the item being meshed.
pub(crate) fn note(kind: RepairKind, count: usize) {
    note_at(kind, ITEM.with(Cell::get), count);
}

/// Notes `count` repairs of a kind to an instance.
pub(crate) fn note_at(kind: RepairKind, instance: u64, count: usize) {
    if count == 0 {
        return;
    }
    LOG.with(|l| {
        let mut l = l.borrow_mut();
        if let Some(r) = l
            .iter_mut()
            .find(|r| r.kind == kind && r.instance == instance)
        {
            r.count += count;
        } else if l.len() < LIMIT {
            l.push(Repair {
                kind,
                instance,
                count,
            });
        }
    });
}

/// The item the repairs noted next are made to.
pub(crate) fn set_item(instance: u64) {
    ITEM.with(|i| i.set(instance));
}

/// Notes again repairs taken with [`take`] (to keep those of the trial
/// whose result is kept, and the ones before it).
pub(crate) fn restore(repairs: Vec<Repair>) {
    for r in repairs {
        note_at(r.kind, r.instance, r.count);
    }
}

/// The repairs noted since the last call.
pub(crate) fn take() -> Vec<Repair> {
    LOG.with(|l| std::mem::take(&mut *l.borrow_mut()))
}
