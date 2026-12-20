use std::{
    env,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn toolchain(home: &Path, dir: &Path) -> Option<String> {
    if env::var_os("RUSTUP_TOOLCHAIN").is_some() || env::var_os("RUSTUP_FORCE_ARG0").is_some() {
        return None;
    }
    for parent in dir.ancestors() {
        for config in ["rust-toolchain.toml", "rust-toolchain"] {
            if parent.join(config).try_exists().ok()? {
                return None;
            }
        }
    }
    let settings = fs::read_to_string(home.join("settings.toml"))
        .ok()?
        .parse::<toml::Table>()
        .ok()?;
    if settings.get("version")?.as_str()? != "12"
        || !settings.get("overrides")?.as_table()?.is_empty()
    {
        return None;
    }
    let name = settings.get("default_toolchain")?.as_str()?;
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
        || !name.ends_with("-pc-windows-msvc")
    {
        return None;
    }
    Some(name.to_owned())
}

pub(super) fn direct(args: &[OsString]) -> Option<Command> {
    let name = args.first()?.to_str()?;
    if !matches!(name, "cargo" | "rustfmt")
        || args
            .get(1)
            .is_some_and(|s| s.to_string_lossy().starts_with('+'))
    {
        return None;
    }
    let user = env::home_dir()?;
    let rust = env::var_os("RUSTUP_HOME").map_or_else(|| user.join(".rustup"), PathBuf::from);
    let cargo = env::var_os("CARGO_HOME").map_or_else(|| user.join(".cargo"), PathBuf::from);
    if !rust.is_absolute() || !cargo.is_absolute() {
        return None;
    }
    let proxy = which::which(name).ok()?;
    let manager = cargo.join("bin/rustup.exe");
    if file_id::get_file_id(&proxy).ok()? != file_id::get_file_id(&manager).ok()? {
        return None;
    }
    let selected = toolchain(&rust, &env::current_dir().ok()?)?;
    let bin = rust.join("toolchains").join(&selected).join("bin");
    let program = bin.join(format!("{name}.exe"));
    if !program.is_file() || !bin.join("rustc.exe").is_file() {
        return None;
    }
    let mut cmd = Command::new(program);
    cmd.env("RUSTUP_TOOLCHAIN", selected)
        .env("RUSTUP_HOME", rust)
        .env("CARGO_HOME", cargo);
    Some(cmd)
}
