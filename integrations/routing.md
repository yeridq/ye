## Ye managed routing

Use Ye 0.18 or newer when available. Prefer `ye status` for repository summaries, `ye diff` for concise patches, `ye compact FILE` for verbose logs, and `ye read`, `ye find`, `ye def` or `ye batch` for targeted source queries. Respect explicit tool requests.

For human-readable output, `ye route --agent -- PROGRAM ARGS...` automatically selects supported summaries for simple Git, RTK, brief-log, Get-Content and literal ripgrep requests. For scripts and pipelines use original executables or `ye native -- PROGRAM ARGS...`. Use the project compiler and package manager for final checks. Never retry a command just because it failed. Use `ye --no-store` for sensitive output. Only run commands authorized by the task.
