use super::{
    kits::{self, Files, Profile},
    suggest,
};
use crate::{Report, brief, cli::Cli};
use anyhow::{Context, Result, ensure};
use clap::{Args, ValueEnum};
use std::{
    fs,
    path::{Component, Path, PathBuf},
};

#[derive(Args)]
#[command(group(clap::ArgGroup::new("source").required(true).args(["task", "file", "kit"])))]
pub struct Start {
    #[arg(value_name = "TASK")]
    task: Option<String>,
    #[arg(
        short,
        long,
        value_name = "BRIEF",
        help = "Read a local Markdown or text task"
    )]
    file: Option<PathBuf>,
    #[arg(long, value_enum, help = "Use a built-in kit for a new project")]
    kit: Option<Aid>,
    #[arg(long, help = "Preview the selection without creating files")]
    plan: bool,
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum Aid {
    NodeHttp,
    PythonExact,
    BlenderShapes,
    BlenderRelief,
    VideoEncode,
    Desktop,
    Roblox,
}

pub(crate) struct Adoption {
    pub aid: Aid,
    files: Files,
    pub ready: bool,
    web_api: bool,
}

impl Aid {
    pub fn name(self) -> &'static str {
        match self {
            Self::NodeHttp => "node-http",
            Self::PythonExact => "python-exact",
            Self::BlenderShapes => "blender-shapes",
            Self::BlenderRelief => "blender-relief",
            Self::VideoEncode => "video-encode",
            Self::Desktop => "desktop",
            Self::Roblox => "roblox",
        }
    }

    fn files(self) -> Files {
        match self {
            Self::Desktop => Profile::Desktop.files(),
            Self::Roblox => Profile::Roblox.files(),
            _ => kits::builtin(self.name()).expect("registered built-in kit"),
        }
    }

    fn tools(self) -> &'static [&'static str] {
        match self {
            Self::NodeHttp => &["node"],
            Self::PythonExact => &["python"],
            Self::BlenderShapes | Self::BlenderRelief => &["blender"],
            Self::VideoEncode => &["python", "ffmpeg", "ffprobe"],
            Self::Desktop => &["cargo"],
            Self::Roblox => &["rojo"],
        }
    }

    fn contract(self, web_api: bool) -> &'static str {
        match self {
            Self::PythonExact => {
                r#"Python 3 standard library. from ye_exact import batch,det,solve,matpow. det(A) exact determinant, solve(A,b) returns Fractions, matpow(A,n,mod=None) takes a matrix power. batch([f,g,...],output="results.json") runs zero-argument functions in order, reports all failures together, prints and saves JSON strings on success. Return integers, Fractions or strings. Use the requested filename or omit output for print only.
Write all cases with small checks or invariants in one pass. Run the complete solver, fix any failures together, then use its printed values for the derivations. No packages to probe."#
            }
            Self::NodeHttp if web_api => {
                r#"In server.js use const {site,fail,checking}=require("./http.cjs"); site(module,{"GET /api/items":()=>items,"POST /api/items":data=>result,"DELETE /api/items/:id":(_, {id})=>result},async (call,assert)=>{const items=await call("GET /api/items"); assert.ok(items.length)})
Handlers return JSON. fail(400,"reason") throws. Serves public/ on 127.0.0.1:PORT. SQLite path: checking?":memory:":"app.sqlite". call("METHOD /api/path",body?,expected?) returns JSON. Body only for POST/PUT/PATCH. Expect 2xx by default or pass a status number or "4xx".
In the last write command run ye run -- node server.js --check public/app.js once. This parses the listed classic scripts (optional), tests static files and runs your callback on a free port. No separate smoke script or server needed.
Optional const g=require("./raster.cjs")(w,h) supports gradient(top,bottom), rect(x,y,w,h,c), oval(x,y,rx,ry,c), line(x,y,X,Y,width,c), poly([[x,y],...],c), pixel(x,y,c), save(path,grain=0). Colors are RRGGBB strings or [r,g,b], optional opacity 0..1 after c."#
            }
            Self::NodeHttp => {
                r#"const {server,body,json,smoke}=require("./http.cjs"); const app=module.exports=server(async(req,res,url)=>{...}); if(require.main===module) app.listen(Number(process.env.PORT||3000),"127.0.0.1")
Handle /api/* here. Other requests serve public/ (index.html at /). await body(req) parses JSON up to 64 KiB. json(res,value,status=200). Once related files are ready, check routes and assets together with await smoke(app,async base=>{...}) using fetch(base+"/..."). Closes automatically.
Optional PNG drawing with const g=require("./raster.cjs")(w,h). g.gradient(top,bottom), g.rect(x,y,w,h,c), g.oval(x,y,rx,ry,c), g.line(x,y,X,Y,width,c), g.poly([[x,y],...],c), g.pixel(x,y,c), g.save("public/art.png",grain=0) returns an absolute path for preview. Top-left origin, RRGGBB or [r,g,b], optional opacity 0..1 after c. Node built-ins only."#
            }
            Self::BlenderShapes => {
                "Clear the default scene and add the script directory to sys.path. from ye_shapes import material,box,cylinder,Batch. material(name,rgb,metallic=0,roughness=.45), box(name,center,size,mat,bevel=0), cylinder(name,center,radius,height,mat,bevel=0,sides=48). b=Batch() supports b.box(center,size,mat), b.rod(start,end,radius,mat,sides=10), b.mesh(vertices,faces,mat) with zero-based indices. b.finish() links one mesh per material.\nfrom ye_scene import publish,point. point(obj,target_vector). End with publish('stem',render='preview.png',width=1440,height=960,studio=True,threads=3). Auto-fits an orthographic camera from +X,-Y,+Z, area lights and 8-sample CPU Cycles. studio=False keeps your camera, lights and engine. Saves .blend, exports GLB without camera or lights, reopens both to check geometry and textures, prints the absolute preview path. Run blender -b -t 3 --python-exit-code 1 -P build.py."
            }
            Self::BlenderRelief => {
                "In Blender add the script directory to sys.path. from ye_relief import Artwork. art=Artwork('input.png') clears the scene, packs the image and sets a pixel-matched orthographic camera. art.rgba is NumPy H×W×4 straight sRGB 0..1, row 0 bottom. art.solid('base',0,.2) extrudes alpha contours with holes and textured front. art.solid(name,z0,z1,mask,side_rgb) adds a boolean mask layer and returns a mesh object. One unit = 100 pixels. End with art.publish('stem','front.png',threads=3) to render transparent, save .blend and GLB and reopen both to check geometry and textures. Prints the absolute preview path. Run blender -b -t 3 --python-exit-code 1 -P build.py."
            }
            Self::VideoEncode => {
                "from ye_encode import encode. encode(frames,(width,height),fps,'output.mp4',wav='sound.wav',threads=3,verify='frames.png') streams contiguous RGB24 buffers (H×W×3 uint8) to H.264 yuv420p CRF 17. Optional WAV is padded/trimmed to stereo AAC 48 kHz. One build checks decoded frame count, duration, codecs and audio peak and writes a contact sheet of six frames, printing its absolute path. verify=True skips the sheet. No OpenCV needed. Run ye run -- python build.py once."
            }
            Self::Desktop => {
                "Edit src-tauri/src/main.rs and ui/index.html. Rust and Tauri IPC are wired. Run ye build."
            }
            Self::Roblox => {
                "Edit src/server/main.server.luau and src/shared/Signal.luau. Run ye build to export the Rojo place."
            }
        }
    }
}

fn support(path: &Path) -> bool {
    matches!(
        path.to_str(),
        Some(".gitignore" | ".gitattributes" | "LICENSE")
    ) || matches!(
        path.extension()
            .and_then(|v| v.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "png"
            | "jpg"
            | "jpeg"
            | "svg"
            | "webp"
            | "gif"
            | "wav"
            | "mp3"
            | "mp4"
            | "ttf"
            | "otf"
            | "md"
            | "txt"
    )
}

fn prepare(aid: Aid, task: &str) -> Result<Option<Adoption>> {
    let files = aid.files();
    let mut pending = vec![PathBuf::new()];
    let mut matched = 0;
    let mut scanned = 0;
    while let Some(parent) = pending.pop() {
        for entry in fs::read_dir(Path::new(".").join(&parent))? {
            scanned += 1;
            if scanned > 128 {
                return Ok(None);
            }
            let relative = parent.join(entry?.file_name());
            let path = relative
                .to_string_lossy()
                .replace(std::path::MAIN_SEPARATOR, "/");
            let meta = fs::symlink_metadata(&relative)?;
            if !kits::regular(&meta) {
                return Ok(None);
            }
            if let Some(data) = files.get(&path) {
                if !meta.is_file()
                    || meta.len() != data.len() as u64
                    || fs::read(&relative)? != data.as_bytes()
                {
                    return Ok(None);
                }
                matched += 1;
            } else if meta.is_dir() {
                if path == ".git" {
                    continue;
                }
                let prefix = path + "/";
                if !files.keys().any(|name| name.starts_with(&prefix)) {
                    return Ok(None);
                }
                pending.push(relative);
            } else if !parent.as_os_str().is_empty() || !meta.is_file() || !support(&relative) {
                return Ok(None);
            }
        }
    }
    if matched != 0 && matched != files.len() {
        return Ok(None);
    }
    Ok(Some(Adoption {
        aid,
        files,
        ready: matched != 0,
        web_api: matches!(aid, Aid::NodeHttp) && (task.is_empty() || task.contains("/api/")),
    }))
}

const USAGE: &str = "Use this API directly. Skip listings, probes and helper reads unless needed. Batch edits with checks. Write UTF-8. Reserve ye run for external programs.";

impl Adoption {
    fn summary(&self, plan: bool) -> String {
        let action = if self.ready {
            "ready"
        } else if plan {
            "would install"
        } else {
            "installed"
        };
        let names = self.files.keys().cloned().collect::<Vec<_>>().join(", ");
        format!(
            "{} {action} · {names}\n{}\n{USAGE}\n{}",
            self.aid.name(),
            brief::environment(self.aid.tools()),
            self.aid.contract(self.web_api)
        )
    }

    pub fn install(self) -> Result<()> {
        if !self.ready {
            kits::install(self.files, Path::new("."), false, false)?;
        }
        Ok(())
    }

    pub fn preload(&self, task: Option<&str>, budget: usize, preview: bool) -> Result<String> {
        let info = self.summary(!self.ready);
        let size = info.chars().count();
        ensure!(
            size <= budget,
            "kit instructions need --budget {size} or more"
        );
        let extra = task
            .map(|t| brief::assets(t, budget - size, preview))
            .unwrap_or_default();
        Ok(if preview { extra } else { info + &extra })
    }
}

pub(crate) fn automatic(task: &str) -> Result<Option<Adoption>> {
    match suggest::select(task) {
        Some(aid) => prepare(aid, task),
        None => Ok(None),
    }
}

pub(crate) fn task_file(path: &Path) -> Result<String> {
    ensure!(
        path.is_relative()
            && path
                .components()
                .all(|p| matches!(p, Component::Normal(_) | Component::CurDir))
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("txt"))
            && brief::allowed(path),
        "use a local Markdown or text brief"
    );
    let input = brief::read(&std::env::current_dir()?.canonicalize()?, path)
        .context("unreadable, linked, large or sensitive brief")?;
    let text = input.trim_start_matches('\u{feff}').trim();
    ensure!(!text.is_empty(), "provide a task");
    Ok(text.to_owned())
}

pub fn execute(start: &Start, cli: &Cli) -> Result<Report> {
    let input = if let Some(path) = &start.file {
        task_file(path)?
    } else {
        start.task.clone().unwrap_or_default()
    };
    let task = input.trim_start_matches('\u{feff}').trim();
    ensure!(start.kit.is_some() || !task.is_empty(), "provide a task");
    let Some(aid) = start.kit.or_else(|| suggest::select(task)) else {
        let status = "No compatible kit\n";
        let fits = cli.raw || status.len() + task.chars().count() < cli.budget as usize;
        return Ok(Report::ok(if start.plan || start.file.is_some() && fits {
            format!("{status}{task}")
        } else {
            task.to_string()
        }));
    };
    let Some(selection) = prepare(aid, task)? else {
        return Ok(Report::ok(format!(
            "No kit installed · existing project or conflicting files\n{task}"
        )));
    };
    let mut status = selection.summary(start.plan);
    let required =
        status.chars().count() + task.chars().count() + if task.is_empty() { 1 } else { 3 };
    if !cli.raw && required > cli.budget as usize {
        return Ok(Report::ok(format!(
            "No kit installed · increase --budget to {required}\n{task}"
        )));
    }
    if start.file.is_some() {
        let room = if cli.raw {
            usize::MAX
        } else {
            cli.budget as usize - required
        };
        status.push_str(&brief::assets(task, room, false));
    }
    if !start.plan {
        selection.install()?;
    }
    Ok(Report::ok(if task.is_empty() {
        status
    } else {
        format!("{status}\n\n{task}")
    }))
}
