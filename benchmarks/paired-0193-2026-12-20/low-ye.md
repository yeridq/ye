# Low | Ye | CLI discovery

**UTC** 06:36:08 to 06:46:09, December 20, 2026  
**Elapsed** 601 seconds · 138 Ye commands · Read-only

### Verified mismatches

| Finding | Evidence |
|---|---|
| `ye ffprobe --help` succeeds, but `ye tools ffprobe` rejects the alias. | [ops.rs:108](../../src/ops.rs:108), [tools.rs:120](../../src/tools.rs:120) |
| `ye tool --help` accepts names from `ye tools`, but listed operations `hash` and `probe` return unknown command through `ye tool`. | [tools.rs:39](../../src/tools.rs:39), [tools.rs:227](../../src/tools.rs:227) |
| `ye tool rg` succeeds. Adding `--timeout 3` makes `rg` unknown. Timed `grep` succeeds. | [tools.rs:352](../../src/tools.rs:352) |
| `rg` help advertises `[-inFlc]`, but `-lc` conflicts. `--max-columns-preview` requires `--max-columns` without documenting that dependency. | [tools.rs:357](../../src/tools.rs:357), [cli.rs:964](../../src/cli.rs:964), [rewrite.rs:159](../../src/workflow/rewrite.rs:159) |
| Guide uses hidden `--depth` alias while tree help exposes only `--max-depth`. Both work. | [GUIDE.md:367](../../GUIDE.md:367), [discovery.rs:36](../../src/discovery.rs:36) |

### Regression cases

- Enumerate canonical operations and visible aliases against discovery.
- Exercise direct, wrapped and timed dispatch with identical read-only inputs.
- Assert documented flag combinations and dependency diagnostics.
- Expand [registry tests](../../tests/cli/tools.rs:592) beyond `py` and `uv`, and [rg help tests](../../tests/cli/operations.rs:698) beyond substring checks.

All five visible top-level aliases resolved correctly. Sampled guide examples and log/filter aliases passed.

**Limitations** Installed binary and source both report 0.19.3. Build identity unverified. No builds, test-suite execution, file edits or destructive commands.
