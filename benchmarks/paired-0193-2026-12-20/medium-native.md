# medium-native

**UTC 06:36:13–06:46:15 · 602 seconds · 54 shell commands**

### Verified issues

1. **Exclusion precedence.** [discovery.rs:100–110](../../src/discovery.rs:100) separates positive and negative globs, losing argument order. Native ripgrep restores `operations.rs` with `-g '!*.rs' -g 'operations.rs'`. The shared matcher excludes it.

2. **Incorrect routed path exclusions.** [discovery.rs:153](../../src/discovery.rs:153) strips the search root. Native `rg --files -g '!tests/cli/operations.rs' tests` returns 25 files. The routed matcher retains all 26. Root-relative matching is intentional for native project commands.

3. **Directory-only exclusions fail.** [discovery.rs:65](../../src/discovery.rs:65) preserves trailing slashes while directory candidates lack them. Native `-g '!cli/' tests` excludes nine files. The shared matcher retains them.

4. **PowerShell filters silently discarded.** [powershell.rs:79](../../src/tools/powershell.rs:79) accepts `-Exclude`, but [commands.rs:25–59](../../src/tools/powershell/commands.rs:25) never applies it. Wildcard paths overwrite `-Include`. Native PowerShell returned 16 files after excluding `productivity.rs`, versus 17 unfiltered.

5. **Incorrect empty-result exit status.** [rewrite.rs:150](../../src/workflow/rewrite.rs:150) maps `rg --files` to the file listing. [query.rs:1428](../../src/query.rs:1428) returns `No matches` with success. Native ripgrep returns empty output and exit 1.

6. **Unix filename ambiguity.** [query.rs:116](../../src/query.rs:116) converts literal backslashes into slashes. Unix filenames `a\b.rs` and `a/b.rs` consequently display identically.

### Regression coverage

[productivity.rs:54–74](../../tests/productivity.rs:54) and [operations.rs:1080–1092](../../tests/cli/operations.rs:1080) cover ordinary exclusions, repeated includes, malformed patterns and ignore rules. Add reversed precedence, anchored paths, trailing slashes, combined PowerShell filters, empty-result status and Unix filename collisions.

**Limitations:** Read-only source inspection. Native Windows ripgrep and PowerShell probes passed. No project execution, builds, edits or Unix runtime testing.
