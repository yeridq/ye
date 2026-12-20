# high-native

**Five diagnostic parsing and deduplication issues identified.**

UTC 06:36:22–06:46:25, December 20, 2026. 603 seconds, 28 PowerShell invocations.

### Regression fixtures

| Fixture | Expected | Traced result |
|---|---|---|
| Repeat identical Rust E0308 headers with `--> src/error.rs:N:13` for lines 4, 9, 4 | 2 distinct, 3 occurrences | 3 distinct, 6 occurrences |
| Same fixture using `lib.rs`, followed by five identical notes per diagnostic | 2 distinct, counts 2 and 1 | 1 distinct, ×3 |
| Messages sharing 500 characters, then suffixes A, B, A | 2 distinct | 1 distinct, ×3 |
| TS2322 type mismatch followed by TS2304 `Cannot find name` | Both retained | Only TS2304 retained |
| Cargo JSON error followed by structured `aborting due to 1 previous error` | 1 diagnostic | 2 diagnostics |

### Root causes

1. [diagnostics.rs:493](../../src/diagnostics.rs:493) checks error keywords before recognizing continuation lines. `error.rs` triggers another diagnostic.
2. [diagnostics.rs:529](../../src/diagnostics.rs:529) evicts the original location when context exceeds five entries.
3. [diagnostics.rs:224](../../src/diagnostics.rs:224) constructs deduplication keys from already-truncated messages and context. The same collision occurs after 300 context characters.
4. [compiler.rs:238](../../src/typecheck/compiler.rs:238) produces TypeScript diagnostics without an `error` keyword. [diagnostics.rs:34](../../src/diagnostics.rs:34) misses ordinary TS2322 messages.
5. [diagnostics.rs:132](../../src/diagnostics.rs:132) formats structured errors without the colon required by the summary filter at line 76.

### Existing coverage

[cli.rs:901](../../tests/cli.rs:901) covers caret labels. [cli.rs:1071](../../tests/cli.rs:1071) covers ANSI normalization, repeated errors and Cargo JSON. [regressions.rs:451](../../tests/cli/regressions.rs:451) covers truncation independently.

**Verification:** In-memory parser model matched six existing test expectations. Independent PowerShell checks confirmed length and context boundaries. All ten modeled fixtures retained results under CRLF normalization.

**Limitations:** Static tracing and independent modeling only. No builds, application execution, benchmark access or project changes. Production execution remains necessary to confirm regressions.
