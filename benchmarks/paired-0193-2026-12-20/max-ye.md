# max-ye

**Read-only audit complete.** 2026-12-20 06:36:45 to 06:46:46 UTC. 601 seconds, 169 Ye commands. No edits, builds or benchmarks.

### Verified failures

| Finding | Regression case |
|---|---|
| [Passing tests displace real errors](../../src/logs.rs:370) | Five distinct `PASS ... renders error message` lines followed by TS2322 and `exit 1` hide TS2322 at budget 256. Default budget also fails with 125 passing lines. |
| [First-line quota wastes available space](../../src/compact.rs:446) | First failure loses `CUSTOMER_LEDGER` despite using only 121 of 256 characters. Prepending `boot` restores it. [Duplicate selection guard](../../src/compact.rs:105) prevents expansion. |
| [Clean counters misdirect excerpts](../../src/compact.rs:61) | `0 errors` followed by 5,800 filler characters and a genuine `ERROR` retains the counter and loses the failure. |
| [Classification stops prematurely](../../src/compact.rs:382) | Four warnings and four distinct failures cause a subsequent `worker exited with code 17` to disappear. Three of either preserve it. |
| [Structured first failure disappears](../../src/logs.rs:663) | `logs --errors -b 256` retains an initial JSON `ok=false` failure with 12 errors, loses it with 13 during [secondary summarization](../../src/main.rs:305). |

### Performance and boundaries

- [Full-input buffering](../../src/compact.rs:536) requires input-sized memory. [JSON sizing](../../src/main.rs:318) additionally serializes the entire text.
- [Sampling](../../src/compact.rs:39) through line 2,048 changes retained details when the second error moves to line 2,049.
- [Deduplication](../../src/compact.rs:404) preserves retry counts for distinct failure 512 but loses them for 513.
- No-store retained failures beyond 16 MiB. Source inspection shows [incomplete replay bypasses adaptive summarization](../../src/main.rs:296).

### Verification

Seven stdin adaptations of [existing tests](../../tests/efficiency.rs:437) passed. Four exercised folding instead of fallback summarization. Five varied-noise detail cases also passed.

**Priority:** Reuse [passing-test exclusions](../../src/diagnostics.rs:384), preserve failure identity across formatting, then redistribute unused selection space.

Limitations include prebuilt binaries, no compiled test suite, no performance measurements and source-only replay analysis.
