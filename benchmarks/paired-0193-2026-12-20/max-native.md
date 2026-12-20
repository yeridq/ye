# max-native

**UTC 06:36:43–06:46:43 | 600 seconds | 28 native shell commands**

### Verified issues

- **Recorded logs lose failure summaries above 16 MiB.** One additional byte marks replay incomplete and switches rendering to prefix clipping. An error at byte 5,000 disappears despite remaining available in memory. [compact.rs:504](../../src/compact.rs:504) · [main.rs:296](../../src/main.rs:296)
- **Passing tests displace genuine failures.** Four warnings and four passing test names containing `error` suppress subsequent `exited with code 7`. At 512 distinct passing names, a genuine error followed by a generic abort disappears even with substantial unused budget. [compact.rs:382](../../src/compact.rs:382) · [logs.rs:370](../../src/logs.rs:370)
- **Long lines hide actionable errors.** A leading `0 errors` attracts excerpt selection before the genuine error later in the line. [compact.rs:61](../../src/compact.rs:61)
- **Distinct diagnostics merge.** Different failures sharing their first 500 characters receive identical deduplication keys. [diagnostics.rs:508](../../src/diagnostics.rs:508) · [diagnostics.rs:224](../../src/diagnostics.rs:224)

### Performance

Compaction buffers the entire input. JSON sizing serializes it before folding. A 16 MiB input of repeated `x\n` requires approximately 40 MiB combined input and temporary serialized payload. Unique noise also triggers classification on every line until both four-entry thresholds are reached. [compact.rs:536](../../src/compact.rs:536) · [main.rs:320](../../src/main.rs:320)

### Regression coverage

Add cases for 16 MiB ±1 byte, three versus four warnings and apparent failures, 511–513 distinct passing names, and 499–501-character shared prefixes.

The existing [assertion-detail test](../../tests/efficiency.rs:477) folds to 201 characters within its 255-character ceiling, bypassing detail selection. Replace repeated progress with unique lines to exercise fallback.

**Limitations:** Read-only source review and in-memory models. 102 model assertions passed. No builds, Rust test execution, benchmark files, or application invocations. No files changed.
