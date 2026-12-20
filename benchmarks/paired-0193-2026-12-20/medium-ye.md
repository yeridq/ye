# medium-ye

**UTC** 06:36:17–06:46:17, 600 seconds. 299 Ye invocations across 54 shell batches.

**Verified issues**

- [discovery.rs:99–110](../../src/discovery.rs:99) separates positive and negative globs, losing ordering. `ye rg -g '!*.rs' -g 'discovery.rs'` cannot restore explicitly included files.
- [discovery.rs:139–153](../../src/discovery.rs:139) bypasses root exclusions. Searching `src src/tools -E tools` restores four excluded matches. Trailing-slash exclusions such as `!tools/` also fail.
- [discovery.rs:172–175](../../src/discovery.rs:172) matches paths relative to each root. This follows Ye’s documented behavior but breaks ripgrep compatibility for `rg GlobBuilder src -g 'src/discovery.rs'`.
- [query.rs:447–458](../../src/query.rs:447) deduplicates lexical paths. Windows case variants, absolute paths and `..` aliases produce duplicate results. Native file identity checks confirmed identical files.
- [query.rs:1427–1431](../../src/query.rs:1427) returns `No matches` with exit 0 for empty `rg --files` results. Ripgrep returns empty output and exit 1.
- [route.rs:81–90](../../src/route.rs:81) propagates incompatible glob semantics into automatic routing.

**Regression coverage**

Extend [productivity.rs:54](../../tests/productivity.rs:54), [operations.rs:696](../../tests/cli/operations.rs:696), and [query_workflows.rs:337](../../tests/query_workflows.rs:337) with reversed glob precedence, directory-only exclusions, overlapping roots, Windows aliases, anchored patterns and empty-result exit codes.

**Verification**

58 targeted comparisons against ripgrep 16. Of 54 valid comparisons, 28 differed in selected paths, 11 differed only in exit behavior, and 15 agreed. Four involved parsing errors. Cases deliberately targeted edge conditions.

Windows runtime verified. Unix behavior reviewed statically. No builds, repository edits, benchmark inspection or test-suite execution.
