# ultra-native

**UTC 06:37:00–06:47:01 | 601 seconds | 45 shell commands**

### Pipeline

[refs.rs:683](../../src/refs.rs:683) resolves names, positions or scoped patterns, deduplicates positions and shares one language-server session. [navigation.rs:396](../../src/navigation.rs:396) handles qualified names, root anchors and overload indexes. [refs.rs:366](../../src/refs.rs:366) requests semantic references excluding declarations. Results are sorted and deduplicated.

### Verified findings

- **Duplicate names work correctly with qualification.** Bare duplicates trigger ambiguity. Direct rust-analyzer probes distinguished both same-named functions and both trait implementations.
- **Import aliases can select unrelated declarations.** [navigation.rs:273](../../src/navigation.rs:273) disables import collection during declaration lookup. [refs.rs:108](../../src/refs.rs:108) reserves server-based name resolution for unsupported parsers. Consequently, an imported alias can disappear from lookup while an unrelated nested declaration remains selectable.
- **Rust-analyzer misses aliased calls.** The project re-exports `active` as `in_session` at [tools.rs:19](../../src/tools.rs:19). A reduced fixture reproduced all five existing call sites. Plain re-export returned five callers. Aliased re-export returned zero callers and only the import reference. Go-to-definition remained correct. The unrelated [brief.rs:664](../../src/brief.rs:664) function remained separate.

### Regression fixtures

Use `api.rs` containing `pub fn save() {}` and a second file containing:

```rust
mod api;
use api::save as keep;
mod other { pub fn keep() {} }
fn run() { keep(); other::keep(); }
```

Assert that bare `keep` cannot silently target `other.keep`. Check positions `4:12` and `4:27` independently. Repeat with plain import, grouped re-export and duplicate trait methods.

### Coverage and limitations

[cli.rs:856](../../tests/cli.rs:856) covers ambiguity. [regressions.rs:833](../../tests/cli/regressions.rs:833) covers batching. [lsp.cjs:49](../../tests/cli/lsp.cjs:49) echoes positions, leaving semantic alias behavior untested.

23 direct rust-analyzer position assertions passed. Version 1.100.0, isolated in-memory workspaces. No Ye execution, builds, project test execution, benchmark access or edits.
