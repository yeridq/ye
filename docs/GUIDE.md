# Ye command guide

Windows-first Rust CLI for starting projects, filtering text, running shell commands, diagnosing failures and navigating source. [Native workflows](#native-workflows) can wait for completion, follow logs, reuse TypeScript checks and run several steps in one process.

## Start with Ye

On Windows x64, sign in to GitHub with an account that can access the [official releases](https://github.com/yeridq/ye/releases). Download and run `Ye-Setup.exe`. Press Enter to install for your account and add Ye to your user PATH, or I to leave PATH unchanged. In a new terminal, run `ye --version` and `ye doctor`.

Run `ye setup` for interactive setup. The menu recommends a preset based on detected agents. A dot beside each agent preset shows its current hook status. Press Esc to leave without changing hooks. You can also select a preset from a script.

| Command | Effect |
| --- | --- |
| `ye setup standalone` | Use the CLI directly with automatic integrations off |
| `ye setup codex` | Enable the Codex hook and common command filters |
| `ye setup claude` | Enable the Claude Code hook and common command filters |
| `ye setup both` | Enable both agents and common command filters |
| `ye doctor` | Inspect tools, duplicate installations, broken or pending hooks, MCP status and cached updates |
| `ye doctor --fix --plan` | Preview repairs to Ye hooks, stale MCP registrations and the managed user PATH |
| `ye doctor --fix` | Apply recognized repairs, then check the result |
| `ye doctor --release` | Check the local release prerequisites and Git state before tagging |
| `ye detach` | Remove managed hooks and MCP registrations belonging to this executable |

Review any pending Codex approval and restart the connected agents. Personal estimates are optional.

Run repairs from the copy you intend to keep. Ye reconnects enabled hooks, removes duplicates it recognizes and updates its own MCP registrations when the old executable is missing. Custom commands, working copies and hook approvals stay intact. Ye can restore its own recorded user PATH entry. A conflicting system PATH entry still requires manual review.

Agent hooks parse simple commands, quoted arguments and pipelines without compiling regular expressions.

## Workflow switches

```powershell
ye switches
ye off
ye on
ye off git logs
ye on git logs
ye off search,read claude
ye on search read claude
```

Use `ye switches` or `ye mode` to see current preferences and active shortcuts. With no names, `off` disables every automatic integration and `on` resets them all to enabled. Supply one or more names separated by spaces or commas. Unknown names abort the whole operation. Explicit Ye commands remain available in either mode. `ye status` still reports Git status.

| Switch | Controls |
| --- | --- |
| `git` | `status` and `diff` |
| `files` | `read`, `search` and `navigation` |
| `logs` | Log summaries and the brief-log replacement |
| `checks` | `check` for TypeScript feedback and `test` for test summaries |
| `agents` | `codex` and `claude` hooks and any linked instruction files |
| `shell` | `rtk` and `brief-log` command replacements |

`ye off rtk` restores the RTK launcher while keeping agent Git preferences. `ye off status` also disables the RTK replacement because it depends on status. The brief-log replacement similarly needs logs. From a completely disabled state, turning on a task category enables the channels for that category. Turning on just an agent enables its task preferences. Use `ye switches` to check the resulting state.

The linked Windows setup stores switches under the user data root in `workflow.json`. It changes only the recognized instruction paragraph and the two shortcut launchers. New agent sessions load the updated preferences. Existing sessions can retain earlier instructions. The shortcut changes apply to the next invocation. Full off restores the previous guidance and launchers. The separate `*.ye-original.cmd` files are needed for native fallback. Keep them in place. Use `ye off` to pause routing. Use `ye detach` before deleting a standalone executable. Managed removal disconnects this copy automatically.

`ye on --link` is the one-time setup for the existing Windows token-saver layout with the Cargo-installed executable, both user instruction files and both launchers in `%USERPROFILE%\.local\bin`. It expects the original token-saver paragraph and creates launcher backups. Other installations can use the route switches without linking files. Avoid mixing the optional standalone agent template below with linked mode.

## Command routing

Enabling agent switches can install hooks. Linked mode also updates the two existing Windows launchers and recognized guidance. The dispatcher leaves shell profiles, aliases and PATH alone.

```powershell
.\ye.exe route --audit
.\ye.exe route --agent --plan -- rtk git status
.\ye.exe route --agent -- git diff --staged
.\ye.exe route -- rg -n error src
.\ye.exe native -- git status --porcelain=v1
```

`route` selects a handler before execution and never retries failures. With no agent flag it streams a simple single-file `cat FILE` and otherwise starts the original executable with inherited stdin, stdout and stderr. This keeps pipes, binary output, long text and program exit codes intact. `native` always requests the external program. Both require executable names or paths. To run a cmdlet, alias, pipeline or shell expression externally, pass its shell and the appropriate arguments. Missing executables return 127. A routing plan never launches the command. Audit checks PATH and reports detected RTK, brief-log and agent executables. It cannot inspect the calling shell's aliases.

For interactive summaries only, `route --agent` also recognizes these forms.

| Input | Handler |
| --- | --- |
| `git status`, `rtk git status` | `ye status` |
| `git diff`, with optional `--cached` or `--staged` | `ye diff` |
| `brief-log FILE` for regular logs up to 16 MiB without a UTF-16 BOM | `ye compact FILE` |
| `Get-Content FILE` | `ye read FILE` |
| `rg -F PATTERN FILE` for a regular file | `ye find -F PATTERN FILE` |

Use plain output for external dispatch. `--raw` disables agent summaries. The comma-separated `YE_ROUTE_ALLOW` and `YE_ROUTE_EXCLUDE` environment variables control which names can use built-in handlers. Exclusions win. Other names still run externally. These preferences are not execution permissions. For an RTK status summary, allow both rtk and git.

Direct `ye git status --porcelain[=v1|=v2]`, common NUL-delimited status forms and `ye git diff --check` use Git on PATH. Add `--staged` to check the index or `-- PATH` to limit the check. Git's diagnostics and exit code pass through unchanged. Direct `ye --raw find` emits nothing and exits 1 on an empty result. Ordinary `ye find` keeps the successful No matches summary. Use the original rg when exact text formatting matters.

`YE_NO_STORE=1` sets the same default as `--no-store` for the process. Replay storage skips captures and remembered arguments matching common credential patterns. This heuristic can miss secrets or skip harmless logs. Terminal output and external tools remain outside this filter.

### Token estimates

Enable workspace tracking with `ye stats on`. Use `ye stats` for all workspaces or `ye stats --local` for the current one. Ye estimates one token per four bytes. Direct savings are captured bytes minus returned bytes across comparable commands, including changes that made output longer.

For changed captures with Codex thread and tool call IDs, Ye stores hashes of both IDs in the metrics log. Statistics look for matching local Codex session records. The first request after a command counts only toward direct savings. Each later request adds the same change again until compaction, rollback, a drop in input size or the end of the available history. Cumulative savings combine all direct savings with that additional reuse. Matched changes shows coverage. Missing records contribute direct savings only.

Press **H** in Statistics or run `ye stats --estimate-history` to project reuse for older captures without IDs. Add `--local` to limit the estimate to this workspace. This reads local Codex command and usage records, including archived sessions. For workspaces with at least three qualifying Ye calls during the tracking period, the projection applies their average number of later requests to older net savings. The scan writes no command text, output or projections to disk.

Both estimates include cached input. Actual savings depend on how much output reached the model and how long it stayed in context. These numbers exclude unrelated prompts, model replies and billing.

### Optional Windows setup

From an extracted release use `.\integrations\manage.ps1 install`. The default managed directory is `%LOCALAPPDATA%\ye\bin`. Use `status`, `update`, `rollback` or `remove` with the same directory. Update keeps one previous executable. An unmanaged binary is never overwritten. In a checkout pass `-Source .\target\release\ye.exe`. Putting a managed binary on PATH is a separate choice. Check which version resolves before enabling agent guidance.

### Licenses and privacy

Run `ye licenses` to preview the license and dependency list. Use `ye --raw licenses` for all notices, including on a standalone installation. See [privacy controls](PRIVACY.md) for replay retention, statistics and cleanup, and [security reporting](../.github/SECURITY.md) for private disclosures.

### Windows updates

For private releases, download and run the latest `Ye-Setup.exe` to upgrade your managed copy. Run `ye update --rollback` to restore the previous build. If Git for Windows is already signed in, `ye update --check` can compare your version with the newest stable Git tag. Check the release page for the installer. Daily updates require a public feed.

In Settings, select **Auto-update Ye**. On an unmanaged Windows x64 copy, press Enter to review the installation. Press I to install a managed copy in `%LOCALAPPDATA%\ye\bin`, add it to your user PATH and enable daily updates. Esc cancels without changes. Open a new terminal to use the installed copy. The original executable stays in place.

The managed install supports these commands in its bin directory.

```powershell
.\ye.exe update --check
.\ye.exe update --changelog
.\ye.exe update
.\ye.exe update --auto on
.\ye.exe update --auto off
.\ye.exe update --rollback
```

A public build includes its release feed. To override it, set `YE_UPDATE_FEED` to an HTTPS URL ending in `latest.json` or pass `--feed URL` to the update command. Use `ye doctor --online` to check now. A managed installation with a feed can check once daily for update notices. Set `YE_NO_UPDATE_NOTICES=1` to suppress these checks. Automatic installation requires opt-in and runs at most once daily when opening the main menu. Rollback restores the previous executable and pauses automatic installation.

Use `ye update --changelog` to read release notes without downloading an executable or installing an update. Before the first public release it shows the notes bundled with this build.

Ye checks the version and SHA-256 for every update. An unsigned build accepts unsigned updates only from the official `yeridq/ye` feed. Ye checks the installer against GitHub’s published asset digest. Previously saved official update settings migrate to the Ye repository. Install v0.19.4 manually if the previous release location is unavailable. This relies on control of the GitHub release account. Windows may warn when you first run an unsigned download. Signed installations require a trusted matching publisher certificate and timestamp. Custom feeds require signing. Use a separately verified package when changing publishers or switching between signed and unsigned builds.

Close active Ye and MCP sessions, then run `ye uninstall` from the managed installation. After rollback to a version without that command, use the latest ZIP’s `.\integrations\manage.ps1 remove`. For a portable copy, use `ye detach` before deleting it. Review custom hooks separately. Personal preferences, saved runs and projects stay on disk.

Preview instructions with `.\integrations\agents.ps1 plan codex` or `.\integrations\agents.ps1 plan claude`. The optional enable and disable actions edit only the managed block in the selected agent's UTF-8 instructions. Supply `-Directory` to target a project instead of the user's agent directory. These are agent preferences. Existing terminal commands remain unchanged.

## Create a project

For a fresh project with a trusted task file, send the brief and matching kit instructions to Codex in its first request.

```powershell
ye codex --dry-run --trust-project --file TASK.md
ye codex --share-context --trust-project --file TASK.md -- --sandbox workspace-write
```

Review the selection first. `--trust-project` permits Ye to suggest checks, language servers and kit setup inside the Codex session. Use it only for trusted projects.

To prepare files locally without starting Codex, use a plain-English request or a brief.

```powershell
ye start --plan "Build a new website with Node"
ye start --file TASK.md
```

`ye start` returns the task, chooses a compatible built-in kit and installs it without running project code or contacting a model. Use `--plan` to preview. The first line identifies installed or already matching files. With `--file`, an unmatched task gets a short “No compatible kit” notice when space permits. The command skips existing source trees, conflicting paths, ambiguous requests, unrelated tasks and common instructions against reuse. If its summary would displace the task, increase `--budget`. Selection is heuristic. Use ordinary `ye brief` for a read-only request.

| Request | Installed files or profile |
| --- | --- |
| Node website | `http.cjs` for JSON routes, local asset checks and API tests, plus `raster.cjs` for local PNG artwork |
| Exact arithmetic with requested Python code | `ye_exact.py` for grouped checks, exact determinants, linear systems and matrix powers |
| Blender modeling | `ye_shapes.py` for batched meshes and `ye_scene.py` for rendering, export and validation |
| Extruded PNG artwork in Blender | `ye_relief.py` for contour tracing, holes, UVs and layered extrusion, plus `ye_scene.py` |
| Video | `ye_encode.py` and `ye_inspect.py` for encoding your RGB frames, synchronizing audio and verifying the finished MP4 |
| Rust/Tauri or Roblox | Complete `desktop` or `roblox` starter |

For a Node server, use `await smoke(app, async base => { ... })` from `http.cjs`. It starts a listener on an ephemeral loopback port, passes its URL to the callback and closes the listener even if the check fails. Keep the normal `app.listen(...)` call inside `if (require.main === module)` so a test can import the server.

For local artwork on Node 22+, use `const g = require("./raster.cjs")(640, 960)`. It supports gradients, rectangles, ovals, polygons, lines and pixels. `g.line(x1, y1, x2, y2, color, opacity)` draws a one-pixel line. To set the width, put it before the color. Opacity is optional. `g.save("public/art.png", 5)` writes a PNG with optional grain and returns the absolute path for preview.

For video, pass `verify="frames.png"` to `encode` in the supplied Python kit. One invocation encodes the MP4, checks the decoded frame count, dimensions, frame rate, duration and codecs, reports the audio peak when available and writes a contact sheet. Use `verify=True` to skip the sheet. Verification is off by default for existing callers. Review the sheet before deciding whether to render again.

For Blender artwork, `Artwork.rgba` contains straight sRGB values in the range 0–1, with row zero at the bottom. Use those values directly when building masks. Remove any workaround that reverses the older kit's extra color conversion when migrating an existing script. The supplied `publish` function reports geometry, texture checks and the preview path together.

### Check a JSON website in one command

For a website with routes under `/api/`, put the client in `public/` and the API in `server.js`. This example uses the `node-http` kit.

```js
const {site, fail} = require("./http.cjs")
site(module, {
  "GET /api/notes/:id": (_, {id}) => {
    if (id !== "1") fail(404, "Unknown note")
    return {id, title: "Draft"}
  }
}, async (call, assert) => {
  assert.equal((await call("GET /api/notes/1")).title, "Draft")
  await call("GET /api/notes/2", 404)
})
```

`ye run -- node server.js --check public/app.js` parses the listed classic scripts without executing them, fetches static files and runs the callback on a temporary loopback port. Omit the script arguments for a site without classic scripts. Normal `node server.js` listens on `127.0.0.1` at `PORT` or 3000. Browser interaction still needs separate testing.

Handlers receive the parsed JSON body, path parameters and URL. Return a JSON value or call `fail(status, message)`. For POST, PUT and PATCH, use `call("POST /api/notes", data, expected)`. For GET and DELETE, use `call("DELETE /api/notes/1", expected)`. Omit the expected status for any 2xx or use a number or `"4xx"`. For SQLite, import `checking` from the helper and open `checking ? ":memory:" : "app.sqlite"` to keep checks out of persistent data.

### Check exact calculations together

`ye start --kit python-exact` supplies a standard-library Python module. Automatic selection looks for an exact calculation and a request to produce Python source. An ordinary math question needs no setup.

```python
from ye_exact import batch, det, matpow, solve

def check_matrix():
    a = [[2, 1], [1, 3]]
    assert solve(a, [4, 7]) == [1, 2]
    return det(a)

def check_power():
    return matpow([[1, 1], [1, 0]], 20, mod=101)[0][1]

batch([check_matrix, check_power], output="results.json")
```

`batch` runs every zero-argument function in order and reports failures together with file locations. On success it prints a JSON array of strings and optionally replaces the specified output file. Return integers, fractions or strings. Return a string to keep leading zeros. `det` and `solve` use exact integers or fractions. `matpow` accepts a nonnegative exponent and an optional positive integer modulus for integer matrices.

### Full starters

To choose a full starter yourself, use `init`.

```powershell
ye init web demo --plan
ye init web demo
Set-Location demo
ye build --plan
ye build
node server.js
```

Open http://127.0.0.1:3000 or run `ye inspect http://127.0.0.1:3000 --width 390 --height 844 --screenshot phone.png` from a second terminal. Stop Node with Ctrl+C.

| Starter | What you edit | What `ye build` does | Requirements |
| --- | --- | --- | --- |
| `web` | `server.js`, `public/index.html` | Parses the server and runs an HTTP smoke test on an ephemeral port | Node 22+ |
| `desktop` | `src-tauri/src/main.rs`, `ui/index.html` | Compiles a Rust/Tauri app with a native command | Rust and Tauri 2 build prerequisites |
| `roblox` | `src/server`, `src/shared` | Builds `place.rbxlx` from the Rojo project | Rojo 7 |
| `blender` | `model.py` | Saves a scene, renders a preview, exports a GLB and reopens both 3D files | Blender with Cycles and glTF support |
| `video` | `build.py` | Encodes RGB frames and checks the MP4 with a contact sheet | Python 3, FFmpeg with libx264 and ffprobe |

`ye init PROFILE [DIR]` defaults to the current directory. It checks all target paths before writing and refuses existing files or linked parents. Starters are embedded in the executable. No package installation runs during initialization. Builds can fetch dependencies and run arbitrary project code. Review unfamiliar recipes with `ye build --plan`. A build uses `ye.build.json`, an explicit `-f FILE`, or the checks detected by `ye verify` when no recipe exists. A recipe contains 1–64 JSON argument arrays, for example `[["node","--check","server.js"],["node","--test"]]`. The first failure stops the build. Use `-t SECONDS` for a per-step timeout. An argument array starting with `"ye"` calls this same executable with `--no-store` so only the outer build saves the step.

`ye fix --plan` previews missing starter files, UTF-8 BOM removal and missing final newlines. `ye fix` applies those changes. Existing source text otherwise stays intact. If you removed or customized the recipe, pass the profile explicitly, for example `ye fix desktop`. Deleted starter files will be recreated. Use this command only when you want them back.

### Reuse code across projects

```powershell
ye kit
ye kit node-http
ye kit node-http --into .
ye remember my-http http.cjs
ye kit my-http --into ../second-project
ye remember my-http --forget
```

Use `ye kit NAME` to check paths and sizes before installing. The other built-ins are `python-exact`, `tauri-ipc`, `luau-signal`, `blender-shapes`, `blender-relief` and `video-encode`. Installation preserves relative paths and refuses collisions. Kits are components. Use a starter for a complete build recipe.

`remember` takes an explicit list of 1–64 relative UTF-8 source paths, up to 512 KiB each and 1 MiB total. It applies the brief path and secret filters, which can miss sensitive text. Review files before saving. A saved kit is a local plaintext snapshot under `YE_HOME/kits` or the default local data root. It persists across projects and workspace purges until explicitly forgotten. Existing kit names cannot be overwritten. Saved kits never enter automatic prompts. `--no-store` hides saved kits and disables saving and forgetting.

### Build and inspect artifacts

```powershell
ye blender build model.py --studio --render --glb --validate
ye blender build build.py --out dist --name sculpture --render hero.png --width 1600 --height 900 --glb --validate
ye inspect dist/sculpture.glb --screenshot angle.png
ye inspect public/index.html --screenshot page.png
ye inspect design.png --screenshot thumbnail.png
ye inspect output.mp4 --screenshot frames.png
```

Video inspection reports decoded frame count, duration, codecs and audio peak when present. Add `--screenshot frames.png` to sample up to six frames across the clip. Inspection rebuilds the sheet if the container's frame count is missing or incorrect.

Blender builds execute the supplied Python file in an empty scene. Only run trusted scripts. The script should leave its objects in the scene. The default output is `SCRIPT_STEM.blend`. `--studio` fits a camera and lights, `--render` defaults to `preview.png`, and `--validate` reopens each output and rejects missing textures, empty meshes and zero-size axes. Outputs with matching names can be replaced. Set `YE_BLENDER` to the executable or put Blender on PATH. Windows also checks installed Blender Foundation directories. The default CPU thread limit is three.

`inspect` reports measurements. Review the screenshot for visual quality. A command failure, unreadable artifact, empty image or invalid 3D scene returns a nonzero status. Possible clipping, silence, black frames, overflow and missing page resources are observations. Page checks run JavaScript in a temporary headless browser profile. Use trusted local HTML or a loopback URL. They require Node 22+ and Chrome or Edge (`YE_CHROME` can specify the executable). Images use Python with Pillow, videos use Python with FFmpeg and ffprobe, and 3D files use Blender. The optional `--screenshot` writes a PNG. `--width` and `--height` default to 1200 and 800.

For browser-restricted sessions, `ye inspect index.html --static` checks the document and metadata without executing JavaScript. A page inspection without a screenshot can fall back to this mode when the browser fails to start. The result identifies the mode and reason. Screenshots require a working browser. A failed capture returns a nonzero status. Run the desktop and phone captures on a host with browser access.

## Start a Codex task

```powershell
ye brief "Explain how src/runner.rs handles timeouts"
ye codex "Explain how src/runner.rs handles timeouts" -- --ephemeral --sandbox read-only
```

`ye codex` sends the task to one `codex exec` session on stdin. Pass `--share-context` to include selected local evidence or command suggestions. The Codex CLI must be installed and signed in. Pass Codex flags after `--`. Start from the target directory. The launcher forwards Codex output and exit status and leaves global Codex instructions, hooks and approval settings alone.

Use `ye codex --share-context -f TASK.md "Keep the layout responsive."` to append instructions to a brief. The local UTF-8 Markdown or text file becomes **user instructions**. Use a file you trust and are permitted to send. Oversized briefs are refused without truncation. Increase `--budget` to fit the file and kit instructions, each checked separately.

For a matching kit, `ye start -f` and `ye codex --share-context --trust-project -f` can include explicitly named top-level PNG dimensions and small SVG sources in the remaining space. SVGs must fit in 1 KiB. The combined asset notes use at most 1,280 characters. Ignore rules and path filters apply. `--dry-run` lists selected asset names. Use `--no-auto` without `--trust-project` for ordinary excerpts without kit setup.

### Automatic command selection

Use `ye codex --dry-run "task"` to see the selection and arguments without executing them or contacting Codex. Replace `--dry-run` with `--share-context` to launch with the selection. No separate model call is needed to choose the command.

| Request | Automatic preload |
| --- | --- |
| `Create a new Rust desktop app` | `start --kit desktop` in a fresh directory |
| `Make a 3D model in Blender` | `start --kit blender-shapes` in a fresh directory |
| `Review my changes` | `review` |
| `List the last three failed runs` | `runs --failed --limit 3` |
| `Which tests import src/runner.rs?` | `affected --tests src/runner.rs` |
| `Are git and cargo on PATH?` | `doctor --require git --require cargo` |
| `Who calls capture in src/runner.rs?` | `refs --callers` with the resolved location when trusted, otherwise source excerpts |
| `Run all checks` | `verify --plan` by default, `verify` when trusted |

The selector uses English phrases, project paths and declarations. Ambiguous targets, mixed requests, ordinary edits and unmatched tasks fall back to `brief`. An unavailable automatic read such as Git status outside a repository also falls back. `--no-auto` always uses ordinary excerpts. `--with` overrides the selector. A request for tests alone can include a check plan to avoid running unrelated build or lint tasks. Suggesting a full verification run requires a clear, unconditional full-suite request or one resolved specification. Restrictions such as “only lint”, approval conditions, unresolved target files and unsupported history filters fall back to a plan or ordinary excerpts. A number next to a time unit never sets a run count.

```powershell
ye codex --dry-run "List the last three failed runs"
ye codex --share-context "Review my changes"
ye codex --share-context --trust-project "Who calls capture in src/runner.rs?"
ye codex --share-context --no-auto "Explain the verification logic in src/checks.rs"
```

`--trust-project` lets Ye suggest verification, reference lookups and kit installation in the Codex session. Session permissions still apply. `--dry-run` shows the selection without running checks or installing kits.

On Windows, automatically selected creation tasks launched with an explicit `--sandbox workspace-write` use temporary replay storage for the child session unless you set `YE_HOME` or `YE_SESSION_HOME`. The temporary folder is removed when the session ends. Saved kits still use the regular data root. For persistent replay in externally managed sandboxes, set `YE_HOME` to a private, writable absolute path.

### Ordinary source excerpts

`brief` can append a short command suggestion for a creation task when the budget allows. A single explicitly read text or Markdown brief can supply the request. This lookup never installs a kit. Use `ye start --file TASK.md` to adopt one.

Use relative paths, method names or distinctive identifiers. When the only named file is a `.log`, `brief` can scan up to 32 MiB for diagnostics. It skips larger logs. For code, it can follow relative imports and include a referenced helper. Excerpts have line numbers and may be partial. Resolve ambiguity with normal tools and run requested tests. The launcher never executes repository code during retrieval.

When a task names a supported tool such as Blender, Node or Cargo, ye checks PATH alongside file discovery. If space remains, it includes the OS, architecture and tool availability without sending executable paths or running the tools. A PATH match does not verify the installed version or that a command will succeed.

Independent source reads run together. Identifier searches reuse the bytes they already read. If two complete source files match byte for byte, the second path points to the first and both sets of relative imports are followed. Partial excerpts and diagnostic logs stay separate.

**Privacy.** With `--share-context`, the launcher can send selected project text to the configured Codex provider. Use `--dry-run` to inspect the selection. `ye brief` previews ordinary source excerpts locally. Ignore rules, hidden paths, symlinks, common credential names and likely secrets are filtered on a best-effort basis for source excerpts. Command results can contain sensitive paths and diagnostics. Use plain Codex without preloading when the source cannot be shared. Ordinary retrieval considers up to 16,000 directory entries, six files and 512 KiB per file. The default 4,000-character cap applies to the combined excerpts. Use `ye --budget 1800 codex --share-context "task"` for a smaller cap.

## Choose a command for Codex

Use `--share-context` and `--with` to select one command. Ye includes the result of `doctor`, `runs` or `verify --plan` in the prompt. Other supported commands are proposed as literal arguments for Codex to run inside its session.

```powershell
ye codex --share-context "Summarize the changes, including untracked paths" --with review
ye codex --share-context "Which tests import this file?" --with affected --tests src/runner.rs
ye codex --share-context "List the latest failures" --with runs --failed --limit 3
ye codex --share-context "Explain the first failing check" --with verify --no-store -f checks.json -- --ephemeral
```

Choose one of `verify`, `affected`, `refs`, `review`, `runs` or `doctor`. Pass the task first, then the command and its literal arguments. A standalone `--` separates Codex flags. The launcher returns the Codex exit code. For a CI exit code run the individual command directly.

Only share authorized project data. `--no-store` skips local log storage. The prompt can still include paths, excerpts or diagnostic output when you enable `--share-context`.

For agents calling Ye during an existing session, the [agent instructions](../integrations/agent-instructions.md) explain when a single result is sufficient. No global configuration is changed.

For a single task, append the [website scope guidance](../integrations/web-scope.md) or [3D logo rendering guidance](../integrations/logo-render.md) to the brief. Both are opt-in. The website guidance limits optional content. The logo guidance groups rendering and verification so a failed check only repeats the affected work.

## Run individual tools

```powershell
ye test --store -- cargo test
ye run --store --timeout 60 -- cargo check --message-format=json
ye errors .\build.log
ye last --failed
ye slice src/cli.rs 1-8 21-30
ye locate Report.render src
ye def Report.ok src --also Report.error
ye find -c 'error TS[0-9]+' ci.log
ye find -l 'struct Report' src tests
ye context summarize src
ye read src/main.rs --symbol Report.render
'[["status"],["find","-i","summarize","src"],["read","src/cli.rs","1-12"]]' | ye batch
```

## Query data and explore a repository

```powershell
ye jq -r '.items[] | select(.failed) | .name' results.json
ye find 'parse' src -g '*.rs' -E generated --context 2
ye files '' src -e rs -e ts --max-depth 3 --hidden
ye tree src --depth 2
ye gh pr -R OWNER/REPO --limit 5
ye gh issue
ye gh ci
ye test --remember -- cargo test parser
ye history 'cargo test' --success
ye rerun y-123456789abc
```

- `jq` (alias `json`) runs jq-style filters through jaq. Omit the file or pass `-` to stream JSON values from stdin. Use `-r` for unquoted strings and `--raw` for unclipped output when piping large results.
- `find`, `files` and `tree` accept repeatable `-g/--glob`, `-E/--exclude` and `-e/--extension`. Globs match basenames or paths relative to each search root. Exclusions prune matching directories. `--hidden` preserves ignore rules. Depth 1 shows immediate children. For `find --context N`, a colon marks hits and a dash marks surrounding lines. Context requires numbered output without selection or summary flags.
- `tree` marks untracked files with `?`, added files with `A`, changes with `M`, conflicts with `U` and directories containing changes with `*`.
- `gh` lists open pull requests, open issues or recent Actions runs. It uses GitHub CLI when installed. Otherwise Ye queries the public GitHub API anonymously using `-R OWNER/REPO` or a GitHub origin. Private repositories require authenticated GitHub CLI.
- `run` and `test` only save command arguments with `--remember`. Arguments are encrypted with the run until expiry or purge. Avoid secrets. Search case-insensitively with `history` and inspect the argument array before using `rerun ID`. Rerun requires a successful record and the same working directory. It uses the saved timeout and current environment.

## Native workflows

These five commands execute inside Ye. They do not start a shell, call a package manager or launch another copy of Ye.

### Wait for work

```powershell
ye watch events.jsonl -t 600
ye watch server.log --from-end --until 'listening on' --fail 'address in use' -i -t 30
ye watch results.json --exists -t 60
ye watch --pid 12345 -t 180
```

`watch` subscribes to directory changes and follows appends, truncation and replacement. By default it reads existing lines and recognizes job events such as `run_start`, `run_end`, terminal states and exit codes. A new start clears a previous completion. For a reused file, pass `--from-end` to wait for future output. Use `--until` for an explicit success pattern, `--fail` for a failure pattern, `-F` for literals or `--change` for the next filesystem change. A timeout returns 124. Process waits use OS notifications on Windows and Linux. Windows also reports the process exit code.

### Read just the events

```powershell
ye logs events.jsonl --changes --new
ye logs events.jsonl --event run_end --fields runId,result.status,result.reason
ye logs --last --errors
ye logs build.log -e 'test|compile' -i -n 5
```

`logs` accepts text, JSONL, a saved run ID or stdin. It keeps the first failure with recent relevant events and collapses repeats. `--new` stores one cursor per local file and consumes complete lines only. Finish a partial line with a newline to include it next time. Use `--raw` to stream original matching lines.

### Reuse TypeScript checks

```powershell
ye check
ye check -p packages/app/tsconfig.json --watch
ye check src/a.ts src/b.ts --strict --full
```

`check` runs the native Rust tsrs compiler in Ye. It loads the project's tsconfig, including inherited settings, or discovers TypeScript files if there is no config. It resolves imports and uses bundled standard library declarations. `--strict` enables strict checks. `--skip-lib-check` skips checking declaration files. Unchanged inputs reuse saved diagnostics. Changing a module invalidates its transitive importers. Changes to global declarations, the file set, configuration or external declarations trigger a full check. `--watch` keeps parsed files in memory and releases replaced versions. Use `--max-runs N` to count reports including the initial one, `-t SECONDS` to limit idle time and `--full` to ignore saved results. Type errors return 2. Compiler versions can differ from a project’s installed TypeScript version.

### Save and run tasks

```powershell
ye task save recent -- logs '{1}' --errors -n '{2}'
ye task recent events.jsonl 3
ye task list
ye task show recent
```

Definitions live in `ye.tasks.json` in the current directory. Use `-f PATH` for another file. Arguments are separate strings. Whole arguments like `{1}` receive the supplied value without shell expansion. A multi-step definition looks like this.

```json
{
  "qa": [["check"], ["logs", "events.jsonl", "--changes"]]
}
```

`ye task qa` validates the full plan and stops on the first failed step. `ye task --parallel qa` runs independent reads and checks concurrently and prints results in definition order. `ye task save qa --steps steps.json` imports the inner array. Use `--replace` to update and `ye task remove qa` to delete. Review task files before running them. Sequential tasks can modify files. External runners, process launchers and nested tasks are rejected.

### Keep output short

```powershell
ye compact build.log
ye --store -b 600 compact build.log
ye last --raw
```

`compact` accepts files, stdin and saved runs. It prioritizes the beginning, first failures, key events and final lines. Successful workflows and verbose command shortcuts default to a 1,200-character budget. Failures, source queries and `--detail` default to 4,000. Set `-b N` explicitly to override. `--raw` bypasses clipping. When replay is enabled, use the printed `ye errors ID --raw` command to recover the original output within the retention limits below.

## Analyze code and data

```powershell
ye ast 'console.log($A)' src -e js
ye review --syntax --patch src
ye scc src --top 5
ye typos src
ye files --min-size 512 --max-size 20480 --modified-within 2d --depth 4
ye find --documents -i 'authentication' docs
ye jdiff before.json after.json
ye yq -r '.jobs.build.steps[].name' workflow.yml
ye csv select name,id users.csv
ye csv stats timings.csv
ye csv join id users.csv scores.csv
ye logs build.jsonl --group-by error --top 10
ye bench --runs 5 --warmup 1 --compare 'git status --short' 'git status --porcelain'
ye verify --actions --plan
ye verify --actions
```

- `ast` searches syntax trees read-only. Each uppercase placeholder binds one named node. Repeated names require identical text. Use `$_` for independent matches.
- `review --syntax` checks staged and unstaged tracked changes separately. It collapses whole files with matching trees and tokens. Other files show changed lines. Use `review --patch` for original hunks. Matching syntax cannot prove equivalent behavior.
- `scc` reports physical lines and approximate branch counts for supported grammars. `typos` checks identifier components and exits 1 for findings. File filters accept bytes and ages ending in s, m, h or d.
- `find --documents` searches extracted PDF, DOCX, PPTX and XLSX text and UTF-8 ZIP entries. Line numbers refer to extracted text. No OCR or nested archive expansion. Document limit is 64 MiB, with 32 MiB for expanded archive contents.
- `jdiff` emits changed JSON pointers and compares arrays by index. `yq` runs jq expressions on YAML, TOML, XML, JSON, CSV and TSV. Set `-p FORMAT` for stdin, which defaults to YAML. XML uses `@name` for attributes, `#text` for mixed text and arrays for repeated children.
- CSV commands require unique headers. Stats use finite numeric cells. Join is an inner join preserving duplicate matches. Use `--raw` for complete output.
- Group filtered logs by dotted JSON field, event, state or error. Missing fields share one bucket. Error grouping skips non-errors without an error field.
- Bench executes each command repeatedly, including warmups. Use trusted, repeatable commands. Each quoted command uses shell-style argument splitting without expansion. Timings include capture overhead. The first failure or timeout stops comparison. Default timeout is 60 seconds per run.
- `verify --actions` runs only [actionlint](https://github.com/rhysd/actionlint) in a repository with GitHub workflows. Install it on PATH. Windows also checks the Ye tools directory under LocalAppData for actionlint 1.7.12. Use `--plan` to preview without execution.

## Shell commands

`ye tools` lists 112 in-process command names and a separate set of operations. `ye tools --check` checks the registry for duplicates. `ye tools NAME` shows scope. Use `ye NAME ...` for direct calls and `ye tool NAME ...` for the shell forms of `find`, `read` and `test`. Those three names retain their project-specific meanings at the top level.

```powershell
ye filter build.log -i -e error -D ':' -f 2 --head 5
ye tool find src -name '*.rs'
ye -C frontend npm run check
ye npx tsc --noEmit
ye Get-Content build.log -Tail 10
ye Get-ItemProperty -LiteralPath build.log -Name Name,Length
ye Rename-Item -LiteralPath build.log -NewName previous.log -WhatIf
ye py -3 -c "print(6 * 7)"
ye uv --version
ye tool --capture --timeout 60 npm test
ye shell bash 'cd src && for f in *.rs; do echo "$f"; done'
ye shell powershell 'Get-Process | Sort-Object CPU -Descending | Select-Object -First 3 Name,CPU'
```

Set `-b N` before the name for another budget. Use `--raw` when another process needs the full result, including each intermediate stage of a pipeline. Prefer `ye filter` for a combined operation, or one `ye shell` invocation for a pipeline. Binary output passes through. `--capture`, `--timeout`, `--json` and `--detail` enable diagnostics. Add `--store` for replay. Use `--no-store` for sensitive results. Direct calls are excluded from read-only batches.

`ye py` uses the installed Python launcher, including interpreter selection such as `-3.12`. `ye uv` uses the installed uv executable. Both must be on PATH for their respective commands. Plain terminal sessions keep interactive prompts. Use `ye --raw py ...` or `ye --raw uv ...` to preserve the original streams in scripts.

`Rename-Item` changes one file or directory name in place. Use `-WhatIf` to preview or `-PassThru` to return the renamed item. Existing destinations are protected even with `-Force`. Use `Move-Item` to change directories.

`Get-ItemProperty` reads file metadata or Windows registry values. Use `-Name` to select fields and `-LiteralPath` for an exact path. The last path component accepts wildcards. For example, `ye --no-store Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion' -Name CurrentBuildNumber` reads one registry value.

### Native scope

These are implementations of common operations. Upstream option and language coverage varies. Embedded shortcuts stay in-process except for machine-readable Git status. Use `ye route` for external fallback. `Start-Process` and `nohup` explicitly create the program requested by the caller. The separate, existing `ye run`, `ye test` and project verification workflows can still launch external programs.

| Names | In-process behavior |
| --- | --- |
| Text and files | Rust matching, column projection, line limits, file I/O and archives. Embedded Bashkit handles other Unix operations and more complex argument forms. Use `-C DIR` to select a working directory for one invocation. |
| Bash | Bashkit runs scripts, redirects, loops and pipelines against a filesystem rooted at the working directory. Use `ye shell bash '...'` to share working directory, variables and loop state. Scripts cannot change the parent terminal. |
| PowerShell | Rust object pipelines support the listed cmdlets, property selection, basic filters and simple expressions. Arbitrary .NET objects, profiles, modules and general PowerShell scripts are outside this subset. Pass trusted input to script modes and `eval`. |
| System and network | Process and disk records, TCP connections, HTTP requests, Windows IPv4 ICMP and local Windows CIM queries. `wmic` supports read-only class queries. |
| Python and Node | Embedded Monty Python and ZapCode JavaScript/TypeScript run inline snippets and scripts. CPython extensions, Node package imports and the full Node API are unavailable. |
| npm and npx | Locked installation, `npm run`, named scripts, `test`, `start`, `stop`, `restart`, `pkg get` and local dependency listing. Scripts must use supported commands. `npx tsx` evaluates TypeScript and `npx tsc --noEmit` uses the same in-process tsrs engine as `ye check`. Arbitrary registry binaries are unsupported. |
| Git | Local status, diff, log, branch name, revision lookup, tracked files, show and init via libgit2. |
| Media | `ffmpeg` supports single-image conversion and scaling. Windows Media handles still frames and MP4 export with optional seek, duration and resizing. Codec availability depends on Windows. |

`ye npm ci` and `ye npm install` support a fresh directory with a matching v2 or v3 package lock. Preview the count with `--dry-run`. Ye checks SHA-512 integrity and package versions before moving staged dependencies into place. It accepts HTTPS tarballs from registry.npmjs.org and relative `file:` tarballs. Existing `node_modules` trees stay untouched. The installer skips lifecycle scripts and executable shims. Dependency resolution, workspace links and lockfile editing require the full package manager.

### Filter a file or stdin

The Rust filter combines common search, column selection and line limits without starting a shell. Omit the file or pass `-` for stdin. Use `--raw` for unbounded line output in a pipeline.

```powershell
ye filter build.log -i -e error -D ':' -f 2 --head 5
ye filter events.tsv --fields 1,3-5 --tail 20
ye filter data.txt --match '^item=' --replace '' --sort --unique --count
ye find 'TODO' src --head 10 --chars 1-100
ye find -F 'warning' build.log --plain --tail 5
```

Processing order is match, skip, head, tail, optional sort, consecutive deduplication and count. Projection applies to the selected text before sorting. `--fields` defaults to tabs and passes through lines without the separator. `--chars` (alias `--cut`) counts Unicode characters. Both accept one-based ranges like `1,3-5,8-`. Sorting retains all selected rows. A tail retains only its last N rows. `ye find` applies limits across all files in search order and keeps source locations unless you specify `--plain`.

## Install or update

From this checkout with Rust 1.100+ and the MSVC C++ build tools, run `cargo install --path . --locked`. Put `%USERPROFILE%\.cargo\bin` on your user PATH. Check `ye --version`. To remove the installed program, run `cargo uninstall ye`. Local logs are separate.

The Windows smoke test `python scripts/check_tools.py` exercises all 112 in-process names with an empty PATH, a fresh data directory, temporary fixtures and a loopback HTTP endpoint. The test driver needs Python. The Ye commands run independently of that interpreter. For repeatable local timing and o200k token counts, build `cargo build --release --example bench`, then run `python scripts/bench_native.py OLD_EXE NEW_EXE`.

## Command guide

| Command | Behavior |
| --- | --- |
| `run -- PROGRAM ARGS...` | Capture a command once. A single executable receives literal arguments. Use an explicit shell for shell expressions. |
| `test -- PROGRAM ARGS...` | Same runner with test totals, matched diagnostics, scanned lines and a count of explicit `FAIL` lines. Check for truncation or incomplete capture before relying on the summary. |
| `errors ID` or `errors FILE` | Inspect a saved run or existing log. Repeated diagnostics show counts in first-seen order. Use `-` for stdin, `--lines 10-40` for a range and `--stream stderr` to select a captured stream. |
| `last [--failed]` | Replay the latest valid run in this workspace. Accepts the same `--stream`, `--lines` and `--raw` flags as a saved ID. No matching run returns 2. |
| `slice FILE RANGE...` | Read 1–64 ranges in one pass. Each range is `N` or `START-END`. Preserve argument order, duplicates and individual errors. Quote paths containing spaces. |
| `read FILE [START-END]` | Read a one-based inclusive range or use `--symbol Type.method`. Compact symbol reads include the file and full declaration range before the body. |
| `find PATTERN [PATH...]` | Search one or more files or directories with a regex. Identical paths are deduplicated. Use `-i` for case-insensitive search or `-F` for literal strings. Use `-c` to count matching lines per file or `-l` to list matching paths. Directory searches omit files with zero hits. |
| `files [NAME] [PATH]` | List visible files matching a case-insensitive substring. Discovery respects ignore files and skips common build directories. |
| `status`, `diff [--staged] [PATH]` | Short Git status or a one-line-context patch. |
| `locate SYMBOL [PATH]` | Show matching syntactic declarations with qualified names and inclusive line ranges. A leaf name can match several definitions. Damaged syntax is marked partial. |
| `def SYMBOL [PATH] [--also SYMBOL]...` | Find declarations and read their bodies in one pass. Accepts up to 64 names, including qualified names. Overlapping bodies share one excerpt. Files with syntax errors return partial locations only. |
| `map [PATH]` | Outline declarations, signatures and imports in Luau, PowerShell, TypeScript/TSX, JavaScript/JSX, Rust and Python. |
| `context TERM [PATH]` | Prioritize definitions, tracked changes, tests and usages. Include diagnostics only with `--run ID`. Matches are syntactic. Use your language server to verify symbol identity. |
| `batch [-f FILE]` | Run 1–64 read-only JSON argument arrays from stdin or a UTF-8 file, from `read` through `context`. Independent queries run concurrently. Identical queries run once. Reads of different ranges or symbols share a snapshot for files up to 512 KiB. Repeated name lookups share a lazily built declaration index. Every input retains its own ordered result and exit status. |
| `doctor [--require EXE]... [--online]` | Check project tools, PATH, agent connections and cached updates. Request a live version check with `--online`. Probe log storage with `--store`. Exit 1 for missing requirements or a failed online check. |
| `review` | Show Git status counts, staged and unstaged shortstats, conflicts, renames and individual untracked paths across the repository. File contents stay out of the report. A path can occur in both tracked counts. |
| `review --patch [PATH]` | Combine repository status with separately labeled staged and unstaged patches. The optional literal path limits hunks. Untracked contents stay out. Use `-d` to include Git object hashes. Available as a direct command only. |
| `affected [--tests] [FILE...]` | Trace likely dependents from changed files, including deleted paths and both sides of renames. Explicit files replace Git discovery. `--tests` filters the result to likely test files. |
| `refs FILE SYMBOL [--also SYMBOL]... [--callers]` | Resolve a declaration or one-based `LINE:COLUMN` through a local stdio language server. List references excluding the declaration, or incoming callers. Columns use UTF-16 code units. |
| `verify [--plan] [-f FILE] [--fail-fast] [-t SECONDS]` | Run checks sequentially, preserve each status and return the first nonzero exit. Cancellation stops the sequence with 130. The timeout applies to each check. |
| `runs [--failed] [--limit N]` | Show recent saved IDs, ages, check types, statuses and durations from this workspace, newest first. Defaults to ten. Replay with `ye errors ID`. |
| `stats [on\|off\|reset]` | Inspect or change opt-in workspace metrics. Reset clears counters. |
| `purge` | Delete this workspace's saved runs and cached project structure. |

### Check a change

```powershell
ye doctor
ye review
ye review --patch src/runner.rs
ye affected --tests src/runner.rs
ye verify --affected --plan
ye verify --affected
ye refs src/runner.rs capture --callers
ye refs src/runner.rs capture --also drain --also heading
ye verify --plan
ye verify --store --timeout 120
ye runs --failed
```

`verify` executes project code. Inspect the plan in a trusted workspace before running it. It checks manifests in the current directory. Cargo uses build, Clippy on all targets and tests. Node runs declared build, lint and test scripts with npm, pnpm, Yarn or Bun. Go runs build, vet and tests over `./...`. Python runs pytest and includes Ruff when configured. `doctor` checks executable availability. Installed modules, toolchain components and project dependencies can still fail during verification.

Run `ye verify --affected --plan` at the Git root to preview tests for staged, unstaged and untracked changes. Remove `--plan` to run them. Ye selects Cargo targets, pytest files and tests for recognized Jest, Vitest, Node and Bun scripts. A clean tree skips testing. Unmapped changes, missing files, mixed runners and unsupported commands fall back to all detected tests. Static imports can miss dynamic dependencies. Use the full suite before release.

To override detection, pass `ye verify -f checks.json`. The explicit file contains 1–64 literal argument arrays, for example `[["cargo","fmt","--","--check"],["cargo","test","--locked"]]`. All entries are validated before launch. No repository check file is loaded implicitly. Use an explicit shell for shell syntax. JSON reports use ordered `items` with per-check exit codes. `--raw` streams child output. Prefer replaying a saved ID to rerunning checks for more detail.

`affected` uses static patterns for local imports in Rust, Python, JS/TS, Luau and PowerShell. It follows transitive imports, handles cycles and uses names and inline Rust test markers to identify tests. It skips ignored files, files over 2 MiB and unreadable text. Dynamic imports, aliases, comments, generated code and dependencies outside those patterns can produce omissions or extra matches. Use this list to prioritize tests. It never narrows `verify`.

`refs` starts a fresh local language server in the workspace. Use repeated `--also` for up to 64 targets in one file, sharing a single session and timeout. Results stay in input order. An invalid name or a timed-out later query leaves earlier answers available. Each invocation starts fresh. Defaults include rust-analyzer, pyright-langserver, typescript-language-server, luau-lsp, gopls and clangd. Use `--server EXE` with repeated `--server-arg=ARG` to override. Use positions for unsupported declaration parsers or ambiguous names. The server must support references or the requested call hierarchy. Results depend on its indexing and project configuration. Missing servers and unsupported operations produce errors. The default timeout is 30 seconds. Use `-t` for larger workspaces. Run only trusted servers in trusted projects. Ye asks rust-analyzer to disable build scripts, procedural macros and save checks and runs it with Cargo offline.

### Evidence in command results

A saved run keeps its original output. `ye errors ID` and `ye last` omit source excerpts from files modified after the saved log. Python tracebacks retain the last frame and message-less exceptions. Long call stacks keep the first callers. Use `--raw` for the original streams.

- `verify` reports step number, program, recognized script path and child exit status. It omits unrelated arguments. Tight budgets reserve status, step number, capture warnings and full saved IDs first. Failures receive detail before passing checks. A budget too small for the step count is rejected before launch. Check the child status if the host shell reduces every failure to 1.
- `affected` lists the results in path order and gives a shortest static import chain for each match. Each edge identifies the importer line and dependency. Shared edges appear once. File counts and skips indicate the search scope.
- `refs` adds matching local source lines where available. For Rust callers, Ye checks server-provided ranges against syntax to discard stored function values. Unresolved sites may still require inspection. Excerpts are limited to eligible local files and filtered for likely sensitive content.
- `runs` includes full replay IDs, file modification times in Unix milliseconds and the selected ordering. Unreadable headers are reported separately and do not consume a match slot. `doctor` lists missing requested tools in request order and never executes them.

### Compact text

The first number on a source block is its starting line. Reads repeat that number every ten lines, counting from the selected range. Search hits and diagnostics keep individual line numbers. Maps show declaration starts. Context groups consecutive matches under one file and role. Successful batch items start with their command name, and failures include their position and status.

Use `--detail` or `-d` for the expanded format, including numbered lines, full symbol ranges, surrounding source and batch headers. JSON keeps expanded text. Successful `test` runs without recognized totals show a brief excerpt with an omission count. Check the saved run for full output. Syntax-based results may need confirmation from a language server.

Use `--budget N` (minimum 256) or `--json` on the wrapper side of `--`. A batch divides the budget between operations. `--raw` removes the cap and conflicts with `--json` and `--detail` anywhere on the wrapper side. The default view omits routine output. When an ID is shown, run `ye errors ID --raw` to replay both byte streams without launching the program again. Each stream retains its own ordering. Combined line numbers count stdout followed by stderr. Source excerpts reflect current files.

Filtered `errors` and `last` ranges count a bare carriage return as a progress line break and CRLF as one break. `--raw --lines` counts LF boundaries only. For progress output, use `ye last -L 3` for the third logical line, or `ye last --stream stdout --raw` for exact original bytes. Range reads stop after the requested section. JSON `truncated` covers incomplete captures, partial diagnostics and budget clipping.

The wrapper exits with the child status. It uses 124 for timeout, 130 for cancellation, 126 for launch failure and 127 for missing executable. Ctrl+C stops verification with 130. An ordinary child exit of 130 follows the first-failure and `--fail-fast` rules. Replay reports its own success while showing the original status. An empty search result exits 0. `batch`, `slice` and multi-target `refs` exit 1 if any item fails, retaining sibling results. Invalid requests normally exit 2.

### PowerShell

Windows PowerShell 5.1 can change nested quotes and empty arguments. For exact arguments, supply a UTF-8 JSON file containing the executable followed by its arguments.

```powershell
$argv = @('node','-e','console.log(process.argv.slice(1))','two words','','a"b')
ConvertTo-Json -InputObject $argv -Compress | Set-Content -Encoding utf8 argv.json
ye run --argv-file argv.json
```

Use `ye batch --file spec.json` for Unicode on legacy PowerShell. The filtered view expects UTF-8. Choose an executable directly when possible. Windows batch files use the platform command interpreter.

### Local data

Command output replay is off by default, including for large results. Use `--store` to keep an encrypted replay. `run --remember` and `test --remember` also store the command arguments. `check` caches content hashes, dependency paths and diagnostics. `logs --new` stores file identity, position, last state and a short content fingerprint. Use `--no-store` for sensitive data and omit `--new` when storage is disabled. `ye purge` clears these caches and saved runs. It leaves task definitions in your project.

`brief` and `codex` cache one directory index under the workspace's local data directory for up to 24 hours. It contains paths, directory timestamps and a fingerprint of the index and ignore rules. Task text and source contents stay out of the index. Source bytes and sensitive-content checks are fresh on each invocation. Changes to directory timestamps or ignore rules invalidate the index. Incomplete walks, small or sparse trees, and linked Git worktrees skip caching. Use `--no-store` to bypass it or `ye purge` to remove it.

With `--store`, `run`, `test` and each launched `verify` check save encrypted output under `%LOCALAPPDATA%\ye` in a workspace-specific directory. Use `--no-store` for sensitive commands. `YE_HOME` overrides the base with an absolute path. Choose a private directory outside the repository. Captures retain the first 16 MiB per stream. Incomplete captures are marked in the filtered view. On save or replay, old runs expire after 24 hours and storage is pruned to 128 MiB per workspace. Idle files remain until the next cleanup or purge.

New saved runs record both stream lengths. Replay rejects files whose lengths have changed. Older logs remain readable, but their original stderr length cannot be verified.

Metrics are off by default. They include the operation name, elapsed time, exit code, sizes and replay/truncation flags. Tracking pauses at 8 MiB until reset. The workspace's metrics and saved kits stay under the regular data root even when `YE_SESSION_HOME` redirects replay storage. Ye keeps usage metrics local. Agent hooks can rewrite supported commands when enabled.

## Verification

Run `.\scripts\release-checks.ps1` on Windows. The [release guide](RELEASING.md) lists the required tools and packaging steps.
