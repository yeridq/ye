# persistent-native

**2026-12-20 06:37:06–06:47:06 UTC · 600 seconds · 36 shell commands**

Read-only review. No builds, test execution, benchmark inspection, or direct access to user history.

### Lifecycle

- [cli.rs:354](../../src/cli.rs:354) gates opt-in storage.
- [storage.rs:492](../../src/storage.rs:492) filters sensitive data, encrypts, publishes without overwriting, then prunes.
- [storage.rs:217](../../src/storage.rs:217) loads newest runs first and skips unreadable records.
- [storage.rs:346](../../src/storage.rs:346) enforces 24-hour expiration and 128 MiB retention.

### Verified issues and regression cases

| Priority | Finding | Regression case |
|---|---|---|
| High | [Migration can restore purged runs](../../src/storage.rs:560). Purge bypasses migration locking. | Pause after metadata verification, execute `--no-store purge`, resume migration. Assert deletion persists. |
| High | [Save can return an already-deleted ID](../../src/storage.rs:521). | Delay a 16 MiB writer while four newer 30 MiB runs publish. Assert returned ID remains readable. |
| Medium | [Cleanup errors conceal successful publication](../../src/storage.rs:522). | Inject deletion failure after publication. Preserve ID and report cleanup failure separately. |
| Medium | [Interrupted saves leave untracked temporary files](../../src/storage.rs:183). | Interrupt before publication. Verify stale temporary files are reclaimed without deleting active writes. |
| Medium | [Latest lookup reopens an evictable ID](../../src/replay.rs:79). | Evict selected failure before reopening. Retain decoded data or retry selection. |
| Low | [Concurrent purges overcount removals](../../src/storage.rs:352). | Both processes enumerate one run. Assert combined removal count equals one. |

### Verification

Checked 61 source anchors. Synthetic models found self-eviction in 49 of 4,845 writer schedules and migration resurrection in 8 of 35 schedules. These counts describe modeled interleavings, not production probabilities.

Existing [migration tests](../../tests/issue_fixes.rs:333) and [corruption tests](../../tests/cli/regressions.rs:328) omit these races.

**Baseline limitation:** One early `rg` search produced Ye’s truncation marker, suggesting automatic rewriting. Subsequent verification used explicit native executables and PowerShell. No explicit Ye or Ye MCP invocation.
