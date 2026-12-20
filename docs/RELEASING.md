# Windows releases

Automated publishing is opt-in. Set the repository variable `YE_AUTO_PUBLISH` to `true` after configuring the release environment. Pushing a stable `vX.Y.Z` tag starts [Publish Windows release](../.github/workflows/publish.yml). The tag must match the version in `Cargo.toml`. Only the publish job has repository write access. Local builds never publish.

## GitHub updates without a signing certificate

Set `YE_UNSIGNED_RELEASE` to `true` in the `release` environment. Use `yeridq/ye` for `YE_RELEASE_REPOSITORY` or leave it unset in that repository. The publish job uses the built-in GitHub token for the same repository. Restrict deployment to version tags. All three jobs use GitHub-hosted Windows runners in unsigned mode.

For private releases, grant users read access to the distribution repository. Users sign in to GitHub and run `Ye-Setup.exe` for each upgrade. A manual `ye update --check` can compare stable tags with an existing Git for Windows sign-in. A tag alone never authorizes a download. Background checks do not use Git credentials. Use `ye update --rollback` to restore the previous managed build.

Daily updates require a publicly accessible feed. Use `ye update --auto on` to enable them when opening the menu and `ye update --auto off` to stop.

Unsigned installations accept unsigned updates only from the exact official feed. Before executing the candidate, Ye verifies its SHA-256 against the [GitHub API](https://docs.github.com/en/rest/releases/releases#get-the-latest-release), then checks the stable tag, asset name, URL, size and uploaded state. Missing or inconsistent metadata stops the update. This trusts the release repository and GitHub over HTTPS. A compromised release account could publish malicious files with matching hashes. Windows can still warn on first download.

## Certificate-signed releases

This is the default when `YE_UNSIGNED_RELEASE` is unset. A signed installation requires the same trusted certificate and a timestamp. Custom feeds always require certificate verification.

1. Choose the official repository or a public repository for a custom feed. Protect the release tags and limit the `release` environment to trusted release tags.
2. Provision a dedicated Windows x64 signing runner with the label `ye-signing`. Restrict its [runner group](https://docs.github.com/en/enterprise-cloud%40latest/actions/how-tos/manage-runners/self-hosted-runners/manage-access) to the trusted release workflow. Keep pull requests and other workflows off this runner. A label alone does not restrict access.
3. Install the MSVC Rust toolchain with rustfmt and Clippy, Visual Studio C++ build tools, Git, PowerShell 7, Python, Node.js and ripgrep. Run `.\scripts\release-checks.ps1` under the runner account to confirm the toolchain.
4. Connect the trusted code-signing certificate and its private key to the runner account's Windows certificate store at `Cert:\CurrentUser\My`. The signing provider must support unattended signing. Keep private keys out of the repository.
5. Set the GitHub Actions variables `YE_SIGNING_THUMBPRINT` and `YE_TIMESTAMP_SERVER` at the repository or `release` environment level. Use the certificate thumbprint without spaces. The Windows SDK's SignTool uses an RFC 3161 timestamp and SHA-256. Run `.\scripts\sign-windows.ps1 -PublicRelease -CheckOnly` with those variables on the runner to check certificate access and trust before building.
6. A separate distribution repository requires `YE_RELEASE_TOKEN` with contents write access limited to that destination. The official release uses the source repository and requires no separate token.

## Publishing

Before opening the source repository to the public, check these settings with a repository administrator.

1. Confirm the intended source remote and audit all branches, tags, commit identities and past artifacts for private data. Enable private vulnerability reporting and verify the reporting link from a contributor account.
2. Keep workflow tokens read-only by default. Protect the default branch, release tags and changes to workflows and release scripts. Limit the `release` environment to protected version tags and require independent approval. Keep the distribution token scoped to the distribution repository.
3. Check repository and organization runner access. Keep signing credentials and persistent self-hosted runners out of public pull request workflows. Prefer the hosted unsigned workflow for a public source repository. See [GitHub's runner security guidance](https://docs.github.com/en/actions/reference/security/secure-use).
4. Run `python scripts/notices.py --check`. After dependency changes, regenerate and review the texts as described in [CONTRIBUTING.md](../.github/CONTRIBUTING.md). The installer embeds both Ye's license and dependency notices. Run `ye --raw licenses` to read them.
5. Once the distribution feed is public, verify an anonymous installer download against its GitHub release digest. Test a managed upgrade from the previous stable build, then rollback in a disposable Windows account. Private downloads and local fixtures cannot exercise anonymous delivery.

Update `docs/RELEASE_NOTES.md` before tagging. The packager copies these notes into the ZIP and the UTF-8 manifest for `ye update --changelog`. Keep the complete manifest within 64 KiB.

Run `ye doctor --release` in the committed checkout. This checks local prerequisites. Confirm the GitHub environment separately. Hosted Windows jobs install the needed Rust components. For a signing runner, run `rustup component add --toolchain stable rust-analyzer rust-src rustfmt clippy`.

The workflow builds from a clean checkout, runs release checks and verifies the package on a second Windows machine. A wrong commit, checksum mismatch or existing equal or newer stable release stops publication. Certificate mode also signs the executable and the management script and rejects a missing timestamp or mismatched publisher.

The official GitHub release uploads only `Ye-Setup.exe`. The ZIP, checksum, versioned binary and manifest stay in the build artifacts. For private releases the publish job authenticates with GitHub, checks the release metadata, downloads the installer and compares its SHA-256 with the verified package. Custom signed feeds publish the full package. Public downloads are checked without credentials.

Share `https://github.com/OWNER/REPO/releases/latest/download/Ye-Setup.exe` with Windows users. The installer offers per-user PATH setup. Close Ye and connected MCP sessions before running `ye uninstall` in a terminal. Removal keeps personal preferences, optional skills, projects and saved runs. Use the current management script with `remove` if a rollback restored a build without the uninstall command.

When the official feed is public, Ye reads the changelog from the latest stable GitHub release and validates the installer digest. Custom feeds use `latest.json` and versioned executables.

## Local verification

Build an unsigned test package with `.\scripts\package.ps1 -Local -Unsigned -OutputDirectory target\ye-auto\dist`. Verify it with `.\scripts\publish.ps1 -Directory target\ye-auto\dist -Tag v0.19.4 -Unsigned`, using the version in `Cargo.toml`. Neither command uploads files. The local manifest records `local` in place of a release commit.

Set `CARGO_HOME` to a private build folder outside the user profile before packaging. The packaging script remaps Rust paths. Native code can embed the original Cargo registry location, so the package and publication checks reject installers containing user profile paths.

Run `.\tests\publication.ps1` to exercise rejection checks offline. Pass `-SignedFixture PATH -SignedScript PATH` with a trusted timestamped executable and management script from the same publisher to verify a complete fixture. Run `.\scripts\package.ps1 -Local` for an unsigned ZIP or add `-SignLocal` to test the local signing process. The local certificate cannot establish public trust. Neither command publishes a release.

To test the public feed with a local build, set `YE_RELEASE_FEED` to `https://github.com/yeridq/ye/releases/latest/download/latest.json` before building. Set `YE_TIMESTAMP_SERVER` to the signing provider's timestamp URL to exercise timestamping. Extract the test ZIP and run `.\ye.exe update --check` from that directory.
