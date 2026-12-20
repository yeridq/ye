---
name: ye-settings
description: Inspect or change Ye switches, agent integrations, usage tracking and personal estimates. Use when someone asks how to save tokens with Ye or tune Ye for a project.
---

Use Ye in the requested workspace. Prefer the matching MCP tool when connected to that workspace. Otherwise run the CLI there or use `ye -C DIR`. Never edit settings files directly.

- Inspect with `ye_settings` or `ye settings`. Workflow switches are global. Check hook status separately from switch state.
- For advice use `ye_savings` or `ye settings advise`. Keep advice read-only. Report only savings estimated from this workspace's measurements. If measurements are unavailable, give general tips without percentages. Suggest a concrete next command.
- For an explicit change, preview with `ye_switches` (enable and disable arrays) or `ye settings set --on search,read --off test`. Omit unused flags. Use exact names or groups. Use `all` only when requested. Check the preview for extra switches, hooks and linked files. Resolve unintended changes before applying.
- For an explicit measurement or tracking request use `ye_preference` (name and enabled) or `ye settings preference NAME on|off`. Global names are `estimates` and `default-stats`. Workspace names are `workspace-estimates` and `stats`. Workspace estimates require global estimates. Workspace stats override the default. Do not opt into collection just to get advice.
- Apply the same authorized request with `apply: true` or `--apply`. Verify the result and mention pending hook approval or a session restart when relevant. Never approve hook trust yourself.
