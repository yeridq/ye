use crate::{
    Report,
    cli::{Cli, Run},
    runner,
};
use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Subcommand};
use serde::Serialize;
use std::{
    env,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};

#[derive(Subcommand)]
pub enum Blender {
    #[command(about = "Run a trusted bpy script in a clean scene and save the result")]
    Build(Build),
}

#[derive(Args, Serialize)]
pub struct Build {
    script: PathBuf,
    #[arg(
        long,
        default_value = ".",
        help = "Directory for .blend, .glb and default render"
    )]
    out: PathBuf,
    #[arg(long, help = "Base filename, defaulting to the script stem")]
    name: Option<String>,
    #[arg(long, help = "Fit a three-quarter camera and add studio lights")]
    studio: bool,
    #[arg(long, num_args=0..=1, default_missing_value="preview.png", value_name="PNG")]
    render: Option<PathBuf>,
    #[arg(long, help = "Export the scene geometry as GLB")]
    glb: bool,
    #[arg(
        long,
        help = "Reopen outputs and check meshes, dimensions and textures"
    )]
    validate: bool,
    #[command(flatten)]
    view: View,
}

#[derive(Args, Serialize)]
pub struct Inspect {
    target: String,
    #[arg(long,alias="metadata-only",conflicts_with_all=["screenshot","html_only","timeout"],help="Read media metadata without decoding frames")]
    metadata: bool,
    #[arg(
        long = "static",
        conflicts_with = "screenshot",
        help = "Check HTML without starting a browser or executing page scripts"
    )]
    html_only: bool,
    #[arg(
        long,
        value_name = "PNG",
        help = "Write a screenshot, thumbnail, contact sheet or 3D preview"
    )]
    screenshot: Option<PathBuf>,
    #[command(flatten)]
    view: View,
}

#[derive(Args, Serialize)]
struct View {
    #[arg(long, default_value_t=1200, value_parser=clap::value_parser!(u32).range(1..=8192))]
    width: u32,
    #[arg(long, default_value_t=800, value_parser=clap::value_parser!(u32).range(1..=8192))]
    height: u32,
    #[arg(long, default_value_t=3, value_parser=clap::value_parser!(u32).range(1..=256))]
    threads: u32,
    #[arg(long, short='t', value_parser=clap::value_parser!(u64).range(1..))]
    timeout: Option<u64>,
}

enum Tool {
    Blender,
    Web,
    Media,
}

fn blender() -> Result<PathBuf> {
    if let Some(path) = env::var_os("YE_BLENDER") {
        return Ok(path.into());
    }
    if let Ok(path) = which::which("blender") {
        return Ok(path);
    }
    #[cfg(windows)]
    if let Some(root) = env::var_os("ProgramFiles")
        && let Ok(entries) = fs::read_dir(PathBuf::from(root).join("Blender Foundation"))
        && let Some(path) = entries
            .flatten()
            .map(|e| e.path().join("blender.exe"))
            .filter(|p| p.is_file())
            .max()
    {
        return Ok(path);
    }
    bail!("install Blender or set YE_BLENDER to its executable")
}

fn png(path: Option<&Path>) -> Result<()> {
    if let Some(p) = path {
        ensure!(
            p.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")),
            "expected a PNG output"
        );
    }
    Ok(())
}

fn invoke(tool: Tool, options: &impl Serialize, view: &View, cli: &Cli) -> Result<Report> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let config = root.join("options.json");
    let summary = root.join("summary.txt");
    fs::write(&config, serde_json::to_vec(options)?)?;
    let mut argv: Vec<OsString> = match tool {
        Tool::Blender => {
            let script = root.join("scene.py");
            fs::write(&script, include_str!("scene.py"))?;
            vec![
                blender()?.into(),
                "-b".into(),
                "--factory-startup".into(),
                "--disable-autoexec".into(),
                "-t".into(),
                view.threads.to_string().into(),
                "--python-exit-code".into(),
                "1".into(),
                "-P".into(),
                script.into(),
                "--".into(),
            ]
        }
        Tool::Web => {
            let script = root.join("inspect.mjs");
            fs::write(&script, include_str!("inspect.mjs"))?;
            vec![
                which::which("node")
                    .context("install Node 22+ for page inspection")?
                    .into(),
                script.into(),
            ]
        }
        Tool::Media => {
            let script = root.join("inspect.py");
            fs::write(&script, include_str!("inspect.py"))?;
            vec![
                which::which("python")
                    .or_else(|_| which::which("python3"))
                    .context("install Python 3 for media inspection")?
                    .into(),
                "-I".into(),
                script.into(),
            ]
        }
    };
    argv.extend([config.into_os_string(), summary.clone().into_os_string()]);
    let mut report = runner::run(
        &Run {
            remember: false,
            argv,
            argv_file: None,
            timeout: view.timeout,
        },
        cli,
    )?;
    if !cli.raw && report.code == 0 {
        let text = fs::read_to_string(summary).context("missing inspection result")?;
        let heading = report.text.lines().next().unwrap_or("");
        report.text = format!("{heading}\n{text}");
        report.truncated = report.capture.incomplete;
    }
    Ok(report)
}

pub fn build(options: &Build, cli: &Cli) -> Result<Report> {
    ensure!(
        options.script.is_file(),
        "missing Blender script: {}",
        options.script.display()
    );
    if let Some(name) = &options.name {
        ensure!(
            !name.is_empty() && !name.contains(['/', '\\', ':']) && !name.ends_with([' ', '.']),
            "expected a base filename"
        );
    }
    png(options.render.as_deref())?;
    invoke(Tool::Blender, options, &options.view, cli)
}

pub fn inspect(options: &Inspect, cli: &Cli) -> Result<Report> {
    if options.metadata {
        return crate::ops::probe(Path::new(&options.target), false);
    }
    png(options.screenshot.as_deref())?;
    let path = Path::new(&options.target);
    let tool = if options.target.starts_with("http://") || options.target.starts_with("https://") {
        let url = url::Url::parse(&options.target)?;
        ensure!(
            matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")),
            "use a loopback page URL"
        );
        Tool::Web
    } else {
        ensure!(path.is_file(), "expected a local file or loopback URL");
        if let Some(output) = &options.screenshot
            && output.exists()
        {
            ensure!(
                output.canonicalize()? != path.canonicalize()?,
                "refusing to overwrite input"
            );
        }
        match path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "blend" | "glb" | "gltf" => Tool::Blender,
            "htm" | "html" => Tool::Web,
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "mp4" | "mkv" | "mov" | "webm"
            | "avi" => Tool::Media,
            _ => bail!("supported: HTML, images, video, .blend, .glb, .gltf"),
        }
    };
    ensure!(
        !options.html_only || matches!(tool, Tool::Web),
        "--static requires HTML or a loopback URL"
    );
    invoke(tool, options, &options.view, cli)
}
