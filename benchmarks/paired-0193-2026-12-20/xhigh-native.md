# xhigh-native

**UTC** 06:36:32 to 06:46:32 · 600 seconds  
**Commands** 34 shell invocations, including 138 Git fixture calls.

### Verified issues

1. **Edited renames mislabeled.** [development.rs:180](../../src/tools/development.rs:180) prioritizes `INDEX_MODIFIED` over `INDEX_RENAMED`. libgit2 sets both for edited renames. Native Git reported `RM` for a 99% similar rename with additional unstaged edits. The formatter produces `MM`.

2. **Rename statistics inflated.** [development.rs:103](../../src/tools/development.rs:103) returns diffs without rename detection. A pure rename reported one file and zero changed lines in Git. Without detection, it reported two files and 599 insertions plus 599 deletions.

3. **Staged deletion hidden.** [development.rs:171](../../src/tools/development.rs:171) prioritizes `WT_NEW`. After `git rm --cached`, native Git reports separate `D` and `??` entries. libgit2 combines their flags, leaving only `??` in this formatter.

4. **Missing patches from subdirectories.** [changes.rs:93](../../src/changes.rs:93) and [changes.rs:144](../../src/changes.rs:144) omit `--no-relative`. With `diff.relative=true`, repository-wide status reported `RM` while both patches and shortstats were empty. Adding the flag restored them.

5. **Filename identity loss.** [query.rs:404](../../src/query.rs:404) decodes Git output lossily before parsing. Twelve distinct filenames became eleven. [changes.rs:569](../../src/changes.rs:569) joins raw filenames with newlines, turning ten valid filenames into eleven output rows.

### Regression coverage

[Existing review tests](../../tests/cli.rs:744) correctly cover rename ordering, spaces and edits across both Git areas. [Focused patch tests](../../tests/cli/regressions.rs:780) cover separate staged and unstaged bodies.

Add cases for edited staged renames, pure rename statistics, cached deletion with retained files, nested relative diffs, embedded newlines and invalid UTF-8.

**Limitations:** Native Git fixtures and pinned libgit2 source inspection only. No application execution, builds or Rust test runs. Project files unchanged.
