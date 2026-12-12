// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

//! The normative rules of the buildingSMART Validation Service, run
//! natively.
//!
//! The rules are the Gherkin features of
//! [ifc-gherkin-rules](https://github.com/buildingSMART/ifc-gherkin-rules)
//! (MIT license, `gherkin/LICENSE`), embedded in the library with the
//! tables they read. Each step of the rules is implemented here, after the
//! Python implementation the validation service runs, so that a model gets
//! the same outcomes: for each rule, whether it applies to the model and
//! the errors (or warnings, for industry practices) it finds.
//!
//! ```no_run
//! # fn f(model: &ifcforge_model::Model) {
//! let rules = ifcforge_rules::Rules::builtin();
//! for r in rules.run(model) {
//!     for e in r.errors() {
//!         println!("{}: {:?} {:?}", r.code, e.instance, e.observed);
//!     }
//! }
//! # }
//! ```

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/embedded.rs"));
}
mod geometry;
pub mod gherkin;
mod ifc;
pub mod pattern;
mod regex;
pub mod report;
mod runner;
mod schema;
mod steps;
mod tables;
mod val;

pub use gherkin::{Feature, ParseError};
pub use runner::{Outcome, RuleResult, Severity};

use ifcforge_model::Model;

/// A set of rules.
pub struct Rules {
    features: Vec<Feature>,
    registry: Vec<steps::StepDef>,
}

impl std::fmt::Debug for Rules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rules")
            .field("features", &self.features.len())
            .field("steps", &self.registry.len())
            .finish()
    }
}

impl Rules {
    /// The rules of the validation service, embedded in the library
    /// (without the disabled ones).
    pub fn builtin() -> Rules {
        let mut features = Vec::new();
        for (path, text) in embedded::FEATURES {
            match gherkin::parse(text) {
                Ok(f) => features.push(f),
                // The embedded rules are checked by the tests.
                Err(e) => debug_assert!(false, "{path}: {e}"),
            }
        }
        features.sort_by(|a, b| a.code().cmp(b.code()));
        Rules {
            features,
            registry: steps::registry(),
        }
    }

    /// Every rule, the disabled ones included.
    pub fn features(&self) -> &[Feature] {
        &self.features
    }

    /// The rule with this code (`ALB001`), case-insensitive.
    pub fn feature(&self, code: &str) -> Option<&Feature> {
        self.features
            .iter()
            .find(|f| f.code().eq_ignore_ascii_case(code))
    }

    /// Runs every enabled rule on a model.
    pub fn run(&self, model: &Model) -> Vec<RuleResult> {
        self.run_with(model, &mut |_, _, _| {})
    }

    /// [`Rules::run`], telling `progress` the rules done, their number and
    /// the code of the rule starting.
    pub fn run_with(
        &self,
        model: &Model,
        progress: &mut dyn FnMut(u64, u64, &str),
    ) -> Vec<RuleResult> {
        self.run_keeping(model, usize::MAX, progress)
    }

    /// [`Rules::run_with`], keeping the first `keep` errors and warnings of
    /// each rule and counting the others (`RuleResult::more_errors`).
    pub fn run_keeping(
        &self,
        model: &Model,
        keep: usize,
        progress: &mut dyn FnMut(u64, u64, &str),
    ) -> Vec<RuleResult> {
        let enabled: Vec<&Feature> = self
            .features
            .iter()
            .filter(|f| !f.has_tag("disabled"))
            .collect();
        let total = enabled.len() as u64;
        let mut out = Vec::with_capacity(enabled.len());
        for (i, f) in enabled.into_iter().enumerate() {
            progress(i as u64, total, f.code());
            // A fresh access per rule: its caches, bounded each, do not add
            // up over the rules.
            let ifc = ifc::Ifc::new(model);
            out.push(runner::run_feature(&ifc, f, &self.registry, keep));
        }
        progress(total, total, "");
        out
    }

    /// Runs one rule on a model.
    pub fn run_one(&self, model: &Model, feature: &Feature) -> RuleResult {
        let ifc = ifc::Ifc::new(model);
        runner::run_feature(&ifc, feature, &self.registry, usize::MAX)
    }
}
