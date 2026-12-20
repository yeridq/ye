# persistent-ye

**UTC 2026-12-20 06:37:16–06:47:16** · 600 seconds · 112 commands, including 111 Ye invocations.

**Lifecycle**

`--store` or `--remember` enables capture. Each stream retains 16 MiB maximum. Encrypted temporary files publish under randomized IDs. Listings and direct lookups enforce 24-hour expiry and 128 MiB workspace retention. Cleanup removes expired records across workspaces. Purge removes recognized workspace records.

**Verified source issues and regression cases**

| Issue | Regression case |
|---|---|
| [Save returns deleted IDs](../../src/storage.rs:521) | Four full captures with fixed timestamps. Earliest timestamp publishes last. Six of 24 modeled publication orders return an already-evicted ID. |
| [Published replay reported as failed](../../src/storage.rs:522) | Inject pruning failure after publication. Assert saved ID remains discoverable and cleanup failure is reported separately. |
| [Interrupted saves escape cleanup](../../src/storage.rs:183) | Terminate after writing `tmp-*`, before publication. Age beyond 24 hours. Verify stale staging files are reclaimed without disturbing active writers. |
| [Migration can resurrect purged records](../../src/storage.rs:560) | Pause after metadata validation, execute `--no-store purge`, resume replacement. Three of ten modeled interleavings restore deleted records. |
| [Latest lookup races eviction](../../src/replay.rs:79) | Evict selected failure before reopening. Verify another retained failure remains replayable. |
| [Concurrent purge overcounts](../../src/storage.rs:352) | Two purges enumerate one file before deletion. Combined removal count should equal one. |

Existing [migration tests](../../tests/issue_fixes.rs:333), [corruption tests](../../tests/issue_fixes.rs:391), and [replay-handle tests](../../tests/cli/regressions.rs:534) leave these schedules uncovered.

**Limitations**

Source inspection and in-memory models only. No project edits, builds, benchmarks or Rust test execution. No live history queried or displayed. Initial `ye tools` omitted `--no-store`, so [automatic maintenance](../../src/main.rs:573) may have run. Incidental storage effects remain unverified.
