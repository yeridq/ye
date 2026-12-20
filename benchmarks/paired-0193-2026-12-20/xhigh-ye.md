# xhigh-ye

**UTC** 2026-12-20 06:36:36 to 06:46:36  
**Duration** 600 seconds  
**Commands** 136 shell commands, including 135 Ye invocations.

### Verified issues

1. **Renames inflate diff statistics.** [development.rs:103](../../src/tools/development.rs:103) returns libgit2 diffs without similarity detection. Comparing `HEAD:src` against the index reproduced a pure rename. Git reported one file, zero additions and deletions. Ye reported two files, +1,684/-1,684. A 75%-similar rename produced +414/-79 in Git versus +1,684/-1,349 in Ye. [Git rename semantics](https://git-scm.com/docs/git-config#Documentation/git-config.txt-diffrenames)

2. **Path filters silently omit changes.** [development.rs:57](../../src/tools/development.rs:57) passes unnormalized pathspecs directly to libgit2. Reproduced successful empty results with `./src/query.rs`, `:(literal)src/query.rs` and `-C src` using `query.rs`. Git returned the expected file.

3. **Edited renames lose their status.** [development.rs:176](../../src/tools/development.rs:176) prioritizes modified over renamed. [libgit2 sets both flags](https://github.com/libgit2/libgit2/blob/v1.9.7/src/libgit2/status.c). A staged edited rename followed by another edit can display `MM` instead of `RM`.

4. **Unusual filenames lose fidelity.** [development.rs:228](../../src/tools/development.rs:228) emits [unescaped libgit2 filenames](https://github.com/libgit2/libgit2/blob/v1.9.7/src/libgit2/diff_print.c). Embedded newlines split records. [query.rs:404](../../src/query.rs:404) also replaces invalid UTF-8 bytes, potentially merging distinct Unix paths.

### Regression coverage

Existing [review tests](../../tests/cli.rs:777) correctly exercise staged renames with unstaged edits and spaces. [Patch tests](../../tests/cli/regressions.rs:780) cover separate staged and unstaged bodies.

Add exact and edited rename comparisons, staged edits before rename detection, nested path filters, tabs, newlines and distinct invalid UTF-8 filenames.

**Limitations** Findings 1–2 reproduced directly. Findings 3–4 verified through source inspection. Ye 0.19.3, Git 2.56.1, commit `53ee9de`. Read-only investigation. No builds, test execution, benchmark inspection or file changes.
