<p align="center">
  <img src="assets/ye.svg" width="236" alt="Ye">
</p>

<p align="center">Less terminal noise for Claude Code and Codex.</p>

<p align="center">
  <a href="https://github.com/yeridq/ye/releases/latest/download/Ye-Setup.exe"><strong>Download for Windows x64</strong></a>
  &middot; <a href="https://github.com/yeridq/ye/releases/latest">Release notes</a>
  &middot; <a href="#how-many-tokens-can-ye-save">Benchmarks</a>
  &middot; <a href="#settings">Settings</a>
</p>

<br>

<p align="center"><img src="assets/menu-framed.png" width="840" alt="Ye terminal menu with Switches selected"></p>

<h2 align="center">How many tokens can Ye save?</h2>

<p align="center">In the checkout demo, PowerShell returned 6,847 tokens. Ye returned 240 and identified the same discount bug. That saved <strong>6,607 output tokens (96.5%)</strong>.</p>

<p align="center"><img src="assets/checkout-framed.gif" width="840" alt="Ye finds why SAVE20 applies 15% instead of 20% in cart.ts"></p>

<div align="center">

| Task | Without Ye | With Ye | Tokens saved |
| --- | ---: | ---: | ---: |
| Summarize logs | 7,213 | 95 | 7,118 (98.7%) |
| Review test failures | 2,471 | 48 | 2,423 (98.1%) |
| Filter a brief-log run | 1,244 | 93 | 1,151 (92.5%) |
| Check Git status | 407 | 190 | 217 (53.3%) |
| Navigate source | 63 | 42 | 21 (33.3%) |
| Codex &middot; four commands | 1,890 | 1,545 | 345 (18.3%) |
| Claude Code &middot; four commands | 1,890 | 1,545 | 345 (18.3%) |
| Check TypeScript | 27 | 22 | 5 (18.5%) |
| Search files | 688 | 568 | 120 (17.4%) |
| Review a diff | 764 | 756 | 8 (1.0%) |
| Read a file | 31 | 31 | 0 (0.0%) |
| Run the RTK shortcut | 190 | 190 | 0 (0.0%) |

</div>

<h2 align="center">Claude Code and Codex</h2>

<p align="center">Run setup once, then choose which agents use Ye.</p>

```powershell
ye setup
ye on claude codex
ye switches
```

Run `ye off claude` or `ye off codex` to disable routing for one agent.

<details>
<summary><strong>All 12 switches and their groups</strong></summary>

Use `ye off logs` to pause log summaries or `ye on logs` to restore them.

| Group | Switches | What Ye does |
| --- | --- | --- |
| `agents` | `claude`, `codex` | Routes commands for each agent independently. |
| `git` | `status`, `diff` | Summarizes changed files and patches. |
| `files` | `search`, `read`, `navigation` | Finds matches, reads lines and locates symbols. |
| Logs | `logs` | Highlights errors and folds repeated output. |
| `checks` | `check`, `test` | Shows TypeScript errors and test failures. |
| `shell` | `rtk`, `brief-log` | Routes shortcuts through `status` and `logs`, respectively. |

Run `ye off` to pause all automatic routing or `ye on` to enable all 12 switches.

</details>

## Settings

Run `ye` and open **Settings**. Use the arrow keys to select a row, Space to toggle it and Esc to return.

<p align="center"><img src="assets/settings-framed.png" width="840" alt="Ye Settings showing personal estimates, repository measurement, workspace statistics and automatic updates"></p>

| Setting | What changes |
| --- | --- |
| **Enable personal estimates** | Show token savings and output processing time after three local runs per switch. Turning this off pauses measurement across projects and keeps saved totals. |
| **Measure this repository or folder** | Include or skip the current project. Git repositories include subfolders. Outside Git, each folder is separate. |
| **Save workspace statistics** | Keep command counts, runtime and output sizes between sessions. |
| **Auto-update Ye** | Checks daily when the menu opens. Private releases require a manual download because Ye checks without signing in. |

Run `ye tools` for all **112 native commands** or `ye tools NAME` for details.
