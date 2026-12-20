Use one targeted Ye command to fill gaps in existing evidence. Follow up only for missing, ambiguous, truncated or conflicting results and required checks.

- `ye brief "task or paths"` selects related excerpts. `ye def NAME [PATH] --also OTHER` finds definitions and bodies together. For one known file use `ye read FILE -s NAME`.
- `ye find -l PATTERN PATH...` lists matching paths. `-c` counts matching lines per file.
- `ye filter LOG -e PATTERN -D ':' -f 2 --head 10` combines matching, column selection and line limits. Use `--tail N` for recent matches. `ye find` accepts the same limits and columns across files.
- `ye watch LOG --until REGEX -t SECONDS` waits for a matching event. `ye logs LOG --changes --new` reads transitions since the last cursor. Use `--errors` for failures.
- `ye check` reuses TypeScript diagnostics. `ye check --watch` keeps parsing state in memory. `ye task --parallel NAME` runs independent saved reads and checks.
- `ye compact LOG` keeps failures and final output. Use `--raw` before a shortcut feeding a pipe. Use `--no-store` for sensitive results.
- `ye tools` lists native operations. Use `ye tools NAME` to check scope. Direct text output is bounded. Use `ye --raw NAME ...` when piping full results. Use `ye tool NAME ...` for the shell forms of find, read and test and `ye -C DIR ...` for a different working directory. `ye shell bash` and `ye shell powershell` support trusted scripts in their embedded subsets. Use `--capture` for diagnostics.
- `ye errors LOG` groups diagnostics in first-seen order. `ye test -- PROGRAM ARGS` reports child exit and matched failures. Replay is off by default. Use `--store` for encrypted replay for up to 24 hours and `--no-store` for sensitive commands.
- `ye codex` sends only the task by default. Preview extra context with `--dry-run` and use `--share-context` only with permission to share it. Project commands and setup run inside the Codex session if permitted.

- `ye verify` runs checks. Preview unfamiliar checks with `--plan`. Report each child exit and script. Wrapper status can differ.
- `ye affected --tests` lists direct and transitive test importers, including re-exports. Use the printed paths for static imports. Investigate skipped files or dynamic imports when relevant.
- `ye refs FILE SYMBOL` asks a language server for references. Add `--callers` for incoming calls.
- `ye review` covers staged, unstaged, renamed and untracked paths.
- `ye runs` lists saved IDs and exits newest first by file modification time. Keep the full `y-` IDs. `--failed` filters before limiting.
- `ye doctor --require TOOL` checks PATH without launching tools. Repeat for each requirement. Missing tools exit 1.

For new work in fresh folders use `ye start -f TASK.md` or `ye start "task"`. Use supplied kit APIs directly. Skip setup for read-only tasks, prohibited reuse or preinstalled kits. Batch writes and checks. Use `ye run` only for external programs. Run trusted recipes with `ye build`. Use `ye inspect FILE --screenshot preview.png` for missing evidence. If browsers are restricted, use Node tests and `ye inspect index.html --static`. Preview restores with `ye fix --plan`. Only use `ye remember` when requested.
