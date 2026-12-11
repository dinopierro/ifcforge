# buildingSMART IFC Gherkin rules

The normative rules of the buildingSMART Validation Service, from
<https://github.com/buildingSMART/ifc-gherkin-rules>, commit
`669bc4accf8aea5c286e60cdf72a2028cf179a6d` (2026-12-08), under the MIT
license in `LICENSE` (Copyright (c) buildingSMART International Ltd).

Kept here, unchanged:

- `rules/`: the rules, one Gherkin `.feature` file each;
- `resources/`: the tables the rules read (CSV);
- `test/files/`: the test files of each rule, named
  `pass-`, `fail-` or `na-` (not applicable) after the outcome the rule
  must give, with their notes.

Left out: the Python implementation of the steps (ifcforge implements
every step itself, in Rust) and the scripts that generated some test
files.
