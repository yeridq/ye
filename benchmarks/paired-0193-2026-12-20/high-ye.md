# high-ye

**UTC** 2026-12-20 06:36:26 to 06:46:26 · 600 seconds  
**Commands** 184 total, 182 Ye invocations  
**Verification** Installed Ye 0.19.3, synthetic stdin fixtures, source inspection. No builds, benchmark work or file changes.

### Verified regressions

Line references below refer to [src/diagnostics.rs](../../src/diagnostics.rs).

| Lines | Fixture | Expected → actual |
|---|---|---|
| 17–59, 493–522 | E0308 followed by `--> src/error.rs:2:12`, then `failure.rs`, then repeat first | 2 distinct, 3 occurrences → 3 distinct, 6 occurrences |
| 85–91, 522 | Identical E0308 locations with `= note: expected u8`, `u16`, `u8` | 2 distinct → 1 ×3. Plain `note:` works |
| 475–479, 494–521 | Python traceback ending `StopIteration`, then Rust warning and two identical compiler errors | Traceback plus error ×2 → traceback only, `truncated=false` |
| 101–134, 432–435 | Bare rustc JSON error, abort summary and failure-note | 1 actionable diagnostic → 3. Cargo-wrapped equivalent produces 2 |
| 224, 247–253, 407, 508 | A/B/A messages differing at character 501, or caret labels at 301 | 2 distinct → 1 ×3, partial flagged |
| 498–500 | 512 unique errors followed by repeat of first | First ×2 → repeat discarded, partial flagged |

**Ye TypeScript round-trip also loses errors.** [compiler.rs:238](../../src/typecheck/compiler.rs:238) emits `a.ts:1:14 TS2322 Type 'string' is not assignable to type 'number'.` Combined with TS2304 containing `Cannot find`, only TS2304 survives. Standard `tsc` formatting preserves both.

**Additional identity decision.** Lines 110–112 select only the first primary span. Changing a second primary span merges distinct records. Reordering identical spans splits them.

### Existing coverage

- [cli.rs:901](../../tests/cli.rs:901) covers caret labels and repeat counts.
- [cli.rs:1071](../../tests/cli.rs:1071) covers ANSI normalization, Rust duplicates and single-span Cargo JSON.
- [regressions.rs:428](../../tests/cli/regressions.rs:428) covers passing-test noise and TypeScript repeats.

Prioritize silent omissions, then compute identity before display clipping. Installed binary matches manifest version. Exact source-to-binary equivalence remains unverified.
