use super::start::Aid;

fn classify(task: &str) -> Option<(Aid, bool)> {
    if task.len() > 8192 {
        return None;
    }
    let lower = task.trim().to_ascii_lowercase().replace('’', "'");
    let text = lower.strip_prefix("please ").unwrap_or(&lower);
    let (verb, rest) = text.split_once(char::is_whitespace)?;
    if !matches!(
        verb,
        "make"
            | "build"
            | "create"
            | "generate"
            | "scaffold"
            | "reconstruct"
            | "design"
            | "develop"
            | "start"
            | "write"
            | "implement"
            | "solve"
            | "calculate"
            | "compute"
    ) || [
        "do not use ye",
        "don't use ye",
        "without ye",
        "existing project",
        "existing app",
        "only explain",
        "do not create",
        "do not write",
        "don't write",
        "don't create",
        "without writing",
        "read-only",
        "read only",
        "only a plan",
        "plan only",
        "no kits",
        "without kits",
        "no kit",
        "no boilerplate",
        "no scaffolding",
        "no starter",
        "no helpers",
        "no libraries",
        "no utilities",
        "no dependencies",
        "no code reuse",
        "no support files",
        "no additional files",
        "without creating files",
        "do not install",
        "don't install",
        "only describe",
        "only plan",
        "proposal only",
        "in an existing",
        "for an existing",
        "no generated code",
        "don't use kits",
        "do not use kits",
        "no reusable code",
        "no extra files",
        "single file",
        "single-file",
        "one file",
        "without external code",
        "without libraries",
        "do not modify",
        "don't modify",
        "dry run",
        "dry-run",
        "no changes",
        "no files",
    ]
    .iter()
    .any(|s| text.contains(s))
    {
        return None;
    }
    let exact = [
        "exact arithmetic",
        "exact integer",
        "exact rational",
        "exact math",
        "exact fractions",
    ]
    .iter()
    .any(|term| rest.contains(term));
    let source = rest
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '.' && c != '_')
        .any(|word| word.trim_end_matches('.').ends_with(".py"))
        || rest.contains("python script")
        || rest.contains("python code")
        || rest.contains("python program")
        || rest.contains("python solver");
    let delivery = text.split(|c: char| !c.is_ascii_alphabetic()).any(|word| {
        matches!(
            word,
            "write"
                | "deliver"
                | "create"
                | "include"
                | "generate"
                | "save"
                | "provide"
                | "produce"
                | "implement"
        )
    });
    if exact
        && source
        && delivery
        && [
            "solve",
            "compute",
            "calculate",
            "write",
            "create",
            "generate",
        ]
        .contains(&verb)
        && ![
            "no python",
            "do not use python",
            "don't use python",
            "inexact arithmetic",
            "do not use templates",
            "don't use templates",
            "without python",
            "no templates",
            "without templates",
            "website",
            "blender",
            "use numpy",
            "use sympy",
        ]
        .iter()
        .any(|s| rest.contains(s))
    {
        return Some((Aid::PythonExact, false));
    }
    if matches!(verb, "solve" | "calculate" | "compute") {
        return None;
    }
    let first = rest.split('\n').next()?.split(". ").next()?;
    let words: Vec<_> = first
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let any = |terms: &[&str]| terms.iter().any(|s| words.contains(s));
    if !matches!(verb, "reconstruct" | "scaffold")
        && !any(&["a", "an", "new", "scratch", "starter"])
    {
        return None;
    }
    let blender = any(&["blender", "glb", "blend", "bpy"])
        || (any(&["3d"]) && (rest.contains(".blend") || rest.contains("blender")));
    let web = any(&["website", "webpage", "web", "site", "html"]);
    let desktop = any(&["tauri", "desktop"]);
    let roblox = any(&["roblox", "rojo", "luau"]);
    let video = any(&["video", "mp4", "ffmpeg", "film"]);
    if [blender, web, desktop, roblox, video]
        .into_iter()
        .filter(|v| *v)
        .count()
        != 1
    {
        return None;
    }
    let bare = [
        "no templates",
        "without templates",
        "don't use templates",
        "do not use templates",
        "template-free",
    ]
    .iter()
    .any(|s| text.contains(s))
        || text
            .split(['.', '\n'])
            .any(|s| s.contains("no ") && s.contains("templates"));
    let aid = if blender {
        if rest.contains(".png")
            && (any(&["logo", "relief", "extrude", "extruded", "artwork"])
                || rest.contains("extrud")
                || rest.contains("orthographic front"))
        {
            Aid::BlenderRelief
        } else {
            Aid::BlenderShapes
        }
    } else if web {
        if [
            "django",
            "flask",
            "react",
            "next.js",
            "nextjs",
            "express",
            "vite ",
            "angular",
            "vue ",
            "svelte",
            "static site",
            "static website",
            "html only",
            "no node",
            "no backend",
            "no server",
            "python",
            "php ",
            "asp.net",
            "golang",
            "rust backend",
        ]
        .iter()
        .any(|s| rest.contains(s))
        {
            return None;
        }
        Aid::NodeHttp
    } else if desktop {
        if any(&["electron", "tkinter", "qt", "wpf", "swift", "winforms"]) {
            return None;
        }
        Aid::Desktop
    } else if roblox {
        Aid::Roblox
    } else {
        Aid::VideoEncode
    };
    Some((aid, bare))
}

pub(super) fn select(task: &str) -> Option<Aid> {
    match classify(task)? {
        (Aid::VideoEncode, _) => Some(Aid::VideoEncode),
        (_, true) => None,
        (aid, false) => Some(aid),
    }
}

pub fn hint(task: &str) -> Option<&'static str> {
    Some(match classify(task)? {
        (Aid::PythonExact, _) => "ye run -- python SCRIPT.py",
        (Aid::NodeHttp, true) => "ye inspect http://127.0.0.1:PORT --screenshot page.png",
        (Aid::NodeHttp, false) => "ye init web or ye start --kit node-http",
        (Aid::BlenderShapes | Aid::BlenderRelief, true) => {
            "ye inspect FILE.glb --screenshot view.png"
        }
        (Aid::BlenderShapes, false) => {
            "ye blender build model.py --studio --render --glb --validate"
        }
        (Aid::BlenderRelief, false) => {
            "ye start --kit blender-relief or ye blender build model.py --render --glb --validate"
        }
        (Aid::Desktop, false) => "ye init desktop then ye build",
        (Aid::Roblox, false) => "ye init roblox then ye build",
        (Aid::VideoEncode, true) => "ye inspect FILE.mp4 --screenshot frames.png",
        (Aid::VideoEncode, false) => "ye init video or ye start --kit video-encode",
        _ => return None,
    })
}
