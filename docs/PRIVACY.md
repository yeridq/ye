# Ye privacy controls

For a sensitive command, use `ye --no-store test -- cargo test` or set `$env:YE_NO_STORE = '1'` in PowerShell for the session. This skips Ye replay storage. Your terminal, shell history, editor, agent and child processes can still record input and output. Avoid putting credentials on the command line.

## Local data

On Windows, Ye uses `%LOCALAPPDATA%\ye` by default. Set `YE_HOME` to an absolute private folder outside your project to change the data root. `YE_SESSION_HOME` can redirect the replay location separately.

| Feature | What it keeps | Controls |
| --- | --- | --- |
| Command replays | Off by default. `--store` saves encrypted output. `run --remember` and `test --remember` also keep arguments and the working directory. Sensitive input detection can miss secrets. | Inspect with `ye runs` and `ye history`. Run `ye cleanup` to remove expired replays across workspaces. |
| Checks and log cursors | File hashes, dependency paths, diagnostics, log positions and fingerprints | Use `--no-store` and omit `logs --new`. |
| Statistics | Workspace names, usage measurements and, when available, hashed Codex thread and tool call IDs. Estimates can read local Codex session records. | Inspect with `ye stats --local`, disable with `ye stats off` or reset workspace totals with `ye stats reset`. |
| Notes and reusable kits | Workspace notes and user-saved source snapshots. Kits are plaintext and shared across projects. | Review before saving. Kits persist until explicitly removed. |

Replays expire after 24 hours. Pruning also limits saved runs to 128 MiB per workspace. Expiration does not guarantee immediate removal from disk.

Run `ye purge` from the workspace to delete its replays and caches. Add `--memory` to remove its notes. **`ye purge --kits` also deletes saved kits across all projects.** Uninstalling Ye leaves preferences and saved data in place.

## Data sent outside Ye

Local file searches and replay inspection run on your machine. Network commands, agent integrations and programs you launch can send data to their providers. For example, `ye codex` passes the task to Codex. Adding `--share-context` can include local excerpts. Review the selection with `--dry-run` before sharing.

Managed update checks contact the configured release service. The official feed uses GitHub. A manual private release check can use existing Git credentials. Background checks do not use Git credentials. Run `ye update --auto off` in a managed installation to disable daily checks.

See the [command guide](GUIDE.md) for detailed controls and [SECURITY.md](../.github/SECURITY.md) for private reports.
