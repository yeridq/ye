# Ye settings for agents

## Install MCP

Run `ye mcp install` once from the copy of Ye you plan to keep. Ye detects Codex and Claude Code by their local profiles or executables and registers this executable for your user account. Restart your agent to load the server. No separate skill is required.

Press **7** in Ye or run `ye mcp` in an interactive terminal to open **MCP**. Select an agent and press Enter or click **Install**. F5 refreshes status. Select **Remove** and confirm to unregister this copy.

| Command | Result |
| --- | --- |
| `ye mcp install` | Connect all detected agents |
| `ye mcp install codex` | Connect Codex only |
| `ye mcp install claude` | Connect Claude Code only |
| `ye mcp status` | Check user registrations without launching agents |
| `ye mcp uninstall` | Remove registrations for this executable |
| `ye mcp uninstall claude` | Disconnect Claude Code only |

Ye leaves customized servers named `ye` untouched. To move Ye, unregister the old copy before installing from the new location. MCP setup leaves hooks, skills and measurement preferences unchanged.

## Install an optional skill

Put this Ye build on PATH. Run the command for your agent, then start a new session.

```text
ye settings install codex
ye settings install claude
```

Codex uses `~/.agents/skills/ye-settings`. Claude uses `~/.claude/skills/ye-settings` or the skills directory in `CLAUDE_CONFIG_DIR`. The installer preserves customized copies. Remove the installed skill directory to uninstall it.

Try "Turn off Ye test summaries and enable search" or "Where can I save more output tokens in this repo?"

## Connect another MCP client

Configure a local stdio server with command `ye` and arguments `["mcp"]`. Use an absolute executable path if needed. To fix the workspace for the server session, use `["-C", "/path/to/project", "mcp"]`. The skill is optional.

| Tool | Purpose |
| --- | --- |
| `ye_settings` | Show global switches, hook status, preferences and workspace |
| `ye_savings` | Suggest focused commands using local measurements when available |
| `ye_switches` | Preview a batch such as `{"enable":["search","read"],"disable":["test"]}` |
| `ye_preference` | Preview a preference such as `{"name":"stats","enabled":false}` |

Both change tools preview by default. Add `"apply":true` to save. Connect only clients you trust to change settings. Enabling an agent can install a hook. A linked setup can update managed guidance or launchers. Hook approval stays with the user.

## Use the CLI

```text
ye settings
ye settings advise
ye settings set --on search,read --off test
ye settings set --on search,read --off test --apply
ye settings preference stats off --apply
```

Switches apply across workspaces. `estimates` enables personal measurements globally. `workspace-estimates` controls participation for this Git repository or folder. `default-stats` sets the global statistics default. `stats` overrides it for this workspace.

Advice leaves collection settings unchanged. After three local runs per category, Ye compares rendered output with available input or raw output. Without comparable measurements, Ye gives general tips without percentages. When workspace stats are on, advice also reports estimated reuse for changed outputs matched to local Codex requests. Cumulative savings include cached input and exclude model billing. Run `ye stats --estimate-history` separately to project reuse for older captures.

Switches show the average time that output processing adds per run. Ye measures elapsed time before and after filtering and formatting within each command. The overhead percentage uses the same runs for both totals. Ye skips timing comparisons until it has three paired measurements.
