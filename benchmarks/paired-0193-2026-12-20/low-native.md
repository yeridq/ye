# low-native

**Baseline audit** · 2026-12-20, 06:36:17–06:46:15 UTC · 598 seconds · 67 recorded shell invocations.

### Verified mismatches

| Finding | Evidence |
|---|---|
| `tools ffprobe` rejects a visible alias of `probe`. | [ops.rs:108](../../src/ops.rs:108), [tools.rs:121](../../src/tools.rs:121) |
| Generated guidance recommends `NAME --help`, but `ls --help` rejects the option and `true --help` silently succeeds. | [workflow.rs:229](../../src/workflow.rs:229), [files.rs:351](../../src/tools/files.rs:351), [shell.rs:122](../../src/tools/shell.rs:122) |
| `rg` appears in operations and supports direct execution, but menu completion omits it. | [menu.rs:49](../../src/menu.rs:49), [tools.rs:354](../../src/tools.rs:354) |
| `rg [-inFlc]` implies combinable flags. `-lc` conflicts. Preview also requires `--max-columns`. | [tools.rs:357](../../src/tools.rs:357), [cli.rs:936](../../src/cli.rs:936), [cli.rs:964](../../src/cli.rs:964) |
| Direct Git shortcuts forward `status --porcelain` and `diff --check`. Explicit `tool git` rejects both. | [main.rs:380](../../src/main.rs:380), [main.rs:403](../../src/main.rs:403), [development.rs:66](../../src/tools/development.rs:66), [development.rs:155](../../src/tools/development.rs:155) |

### Verification

- All 112 native registry names matched the expected test set.
- Four embedded JSON examples parsed successfully.
- Fourteen operation help cases covered canonical Clap commands. `rg` receives separate coverage.
- Existing tests exercise `adaptive`, `json`, and `remove` aliases.

### Suggested regressions

1. Compare canonical and alias discovery results.
2. Validate every advertised help invocation.
3. Compare menu completion against callable operations.
4. Test conflicting search flags and preview dependencies.
5. Compare both Git dispatch forms with machine-readable flags.

**Limitations:** Read-only static audit. No Ye invocation, MCP, builds, test execution, or file changes. Runtime behavior remains unverified.
