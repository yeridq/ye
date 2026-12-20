# ultra-ye

**Audit complete** · 06:37:04–06:47:04 UTC · 600 seconds · 143 commands, 142 through Ye.

### Verified issues

1. **High severity. False zero references.** [refs.rs:261](../../src/refs.rs:261) disables rust-analyzer automatic reload. [refs.rs:213](../../src/refs.rs:213) accepts a quiescent server despite its workspace reload warning. `charge` returned zero references. Enabling reload in an in-memory diagnostic adapter returned all six verified calls, including three through aliases. Replaying these locations confirmed Ye preserves all six.

   A warning paired with an empty array also passed the deletion preview guard at [refs.rs:822](../../src/refs.rs:822). No deletion applied.

2. **Imported names excluded from selection.** [navigation.rs:293](../../src/navigation.rs:293) omits imports during declaration lookup. In [files.rs:1](../../src/ops/files.rs:1), both `limits` and `archive_limits` fail by name. Position `228:24` and a unique capture succeed. Re-exported `symbols` selects the same-named module instead of the function.

3. **Generic qualification gap.** [navigation.rs:330](../../src/navigation.rs:330) preserves generic arguments. `Window::push` fails while `Window<T>::push` and `push` select [filter.rs:145](../../src/filter.rs:145).

### Pipeline and regression cases

[lookup](../../src/refs.rs:683) resolves declarations or UTF-16 positions, deduplicates requests, queries LSP with declaration exclusion, then sorts and deduplicates locations.

- Four `run` declarations correctly trigger ambiguity. `run[3]`, `Archive::run` and `/Archive.run` select line 199.
- Add fixtures for a renamed import beside a same-named local function, generic methods, and a server returning a reload warning followed by an empty array.
- Existing [ambiguity tests](../../tests/cli.rs:856) and [batch tests](../../tests/cli/regressions.rs:833) cover baseline behavior. The real caller test is ignored.

**Limitations** · Read-only inspection and installed Ye 0.19.3 probes. No builds or test-suite execution. Two secondary queries timed out during the reload comparison. Source diff clean.
