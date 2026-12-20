# Contributing to Ye

For a bug, include a small example that runs in a fresh directory. For a feature, show the command you wanted to run and the output you expected. Check [SECURITY.md](SECURITY.md) before sharing sensitive details.

## Build on Windows x64

Install Git, the Visual Studio C++ build tools with a Windows SDK, and stable Rust for MSVC through rustup. The minimum Rust version is in [Cargo.toml](../Cargo.toml). The CI checks also use Python 3.12 and ripgrep.

From the repository root in PowerShell, run

```powershell
rustup component add rustfmt clippy
cargo build --locked --bin ye
.\target\debug\ye.exe --version
.\target\debug\ye.exe --no-store read docs/GUIDE.md 1-5
```

Use the local executable while developing so your installed copy and agent settings stay unchanged.

## Test a change

Add a regression test for the behavior you changed. Unit tests live alongside the Rust code. Command tests live in [tests](../tests/). For example, run the managed installer tests with `cargo test --locked --test managed_windows`.

```powershell
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
python -B scripts/test_regressions.py
```

For output changes, check normal, `--raw` and `--json` modes, exit codes and small budgets. Use synthetic paths and data in tests.

After changing dependencies, update the lockfile and run `python scripts/notices.py`. It reads Cargo packages and fetches missing license files from their upstream revisions. Review the resulting [notices](../docs/THIRD_PARTY_NOTICES.md), especially for newly added packages. Run `python scripts/notices.py --check` to compare the inventory with Cargo.

## Open a pull request

Keep the change focused. Describe the problem, how to reproduce it and which checks you ran. Mention any skipped checks. Update the [command guide](../docs/GUIDE.md) when behavior changes. Remove local paths, credentials and real command histories from examples and logs.

Ye is distributed under the [MIT license](../LICENSE).
