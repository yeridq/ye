use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

fn ye(root: &Path, args: &[&str]) -> String {
    let result = Command::new(env!("CARGO_BIN_EXE_ye"))
        .current_dir(root)
        .env("YE_HOME", root.join(".state"))
        .arg("--no-store")
        .args(args)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    String::from_utf8(result.stdout).unwrap()
}

#[test]
fn file_briefs_report_no_selection_without_crowding_out_the_task() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let task = "Find the first prime greater than 300.";
    fs::write(root.join("notes.md"), task).unwrap();
    let output = ye(root, &["start", "--file", "notes.md"]);
    assert_eq!(output.trim(), format!("No compatible kit\n{task}"));
    let long = "x".repeat(250);
    fs::write(root.join("notes.md"), &long).unwrap();
    assert_eq!(
        ye(root, &["-b", "256", "start", "-f", "notes.md"]).trim(),
        long
    );
    assert_eq!(fs::read_dir(root).unwrap().count(), 1);
}

#[test]
fn explicitly_named_large_log_preloads_distinct_diagnostics_without_source() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("other.ts"), "SHOULD_STAY_LOCAL\n").unwrap();
    let first = "other.ts(1,3): error TS2304: unknown symbol\n";
    let last = "main.ts(7,4): error TS2322: invalid type\n";
    let log = format!(
        "{first}{}{last}{first}",
        "PASS renders error state\n".repeat(24000)
    );
    fs::write(root.join("build.log"), &log).unwrap();
    let report = ye(root, &["brief", "Diagnose build.log"]);
    assert!(
        report.contains("Scanned 24003 lines · 2 distinct diagnostics"),
        "{report}"
    );
    assert!(report.contains("3 occurrences"), "{report}");
    assert!(report.contains("unknown symbol (×2)"), "{report}");
    assert!(report.find("TS2304").unwrap() < report.find("TS2322").unwrap());
    assert!(!report.contains("SHOULD_STAY_LOCAL") && !report.contains("PASS"));
    assert_eq!(ye(root, &["--raw", "errors", "build.log"]), log);
    fs::write(root.join("large.txt"), &log).unwrap();
    assert!(ye(root, &["brief", "read large.txt"]).trim().is_empty());
    assert!(
        ye(root, &["brief", "compare build.log and large.txt"])
            .trim()
            .is_empty()
    );
    fs::write(root.join("build.log"), format!("{log}password = hidden\n")).unwrap();
    assert!(ye(root, &["brief", "read build.log"]).trim().is_empty());
    fs::write(
        root.join("build.log"),
        "error: \u{1b}[31mto\u{1b}[0mken=hidden",
    )
    .unwrap();
    assert!(ye(root, &["brief", "read build.log"]).trim().is_empty());
}

#[test]
fn http_kit_smoke_runs_in_process_and_releases_the_listener_on_failure() {
    if which::which("node").is_err() {
        return;
    }
    let dir = tempdir().unwrap();
    let root = dir.path();
    let status = ye(root, &["start", "Build a new Node website"]);
    assert!(status.contains("smoke(app,") && status.contains("require.main===module"));
    let script = r#"
const {server,json,body,smoke}=require('./http.cjs')
const assert=require('node:assert/strict')
const app=server(async(req,res)=>json(res,await body(req),201))
async function test() {
  await assert.rejects(smoke(app,async base=>{
    assert.match(base,/^http:\/\/127\.0\.0\.1:\d+$/)
    const reply=await fetch(base+'/api/item',{method:'POST',body:'{"n":7}'})
    assert.equal(reply.status,201)
    assert.deepEqual(await reply.json(),{n:7})
    throw new Error('check failed')
  }), /check failed/)
  assert.equal(app.listening,false)
  assert.equal(await smoke(app,async base=>(await fetch(base+'/api/item')).status),400)
  assert.equal(app.listening,false)
}
test().catch(err=>{console.error(err);process.exitCode=1})
"#;
    let out = Command::new("node")
        .current_dir(root)
        .args(["-e", script])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let starter = root.join("starter");
    ye(root, &["init", "web", "starter"]);
    let recipe = fs::read_to_string(starter.join("ye.build.json")).unwrap();
    assert!(!recipe.contains("--test"));
    ye(&starter, &["build"]);
}

#[test]
fn node_raster_writes_layered_png_without_external_modules() {
    if which::which("node").is_err() {
        return;
    }
    let dir = tempdir().unwrap();
    let root = dir.path();
    let info = ye(
        root,
        &["start", "Create a Node website with local illustrations"],
    );
    assert!(info.contains("raster.cjs"));
    let script = r#"
const assert = require('node:assert/strict')
const fs = require('node:fs')
const {inflateSync,crc32} = require('node:zlib')
const raster = require('./raster.cjs')
assert.throws(()=>raster(0,9), RangeError)
const {gradient,rect,oval,line,poly,pixel,save}=raster(20,12)
assert.throws(()=>line(0,0,1,1,1),/Missing color in line.*after the line width/)
assert.throws(()=>pixel(0,0,[1,2]),/Invalid color in pixel/)
assert.throws(()=>gradient('ffff00',[1,2,NaN]),/Invalid color in gradient/)
assert.doesNotThrow(()=>rect(0,0,1,1,new Uint8ClampedArray([1,2,3])))
gradient('#000000','ffffff')
rect(-4,-2,10,6,'ff0000')
pixel(1,1,[0,0,255],.5)
oval(10,5,2,3,'00ff00')
poly([[13,2],[19,2],[16,9]],'0000ff')
line(0,8,10,8,1,'ffaa00')
assert.equal(save('public/test.png'),require('node:path').resolve('public/test.png'))
const data=fs.readFileSync('public/test.png')
assert.equal(data.subarray(0,8).toString('hex'),'89504e470d0a1a0a')
let row
for(let i=8; i<data.length;) {
  const n=data.readUInt32BE(i)
  assert.equal(data.readUInt32BE(i+8+n),crc32(data.subarray(i+4,i+8+n)))
  if(data.toString('ascii',i+4,i+8)==='IDAT') row=inflateSync(data.subarray(i+8,i+8+n))
  i+=n+12
}
const color=(x,y)=>row.subarray(61*y+3*x+1,61*y+3*x+4).toString('hex')
assert.equal(color(0,0),'ff0000')
assert.equal(color(1,1),'800080')
assert.equal(color(10,5),'00ff00')
assert.equal(color(16,4),'0000ff')
assert.equal(color(4,8),'ffaa00')
assert.equal(color(9,11),'ffffff')
save('public/grain.png',9)
save('public/test.png')
assert.deepEqual(data,fs.readFileSync('public/test.png'))
assert.notDeepEqual(data,fs.readFileSync('public/grain.png'))
"#;
    let result = Command::new("node")
        .current_dir(root)
        .args(["-e", script])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
}

#[test]
fn encoding_verifies_the_actual_streams_and_frames_in_one_build() {
    if ["ffmpeg", "ffprobe"]
        .iter()
        .any(|p| which::which(p).is_err())
    {
        return;
    }
    let Ok(python) = which::which("python").or_else(|_| which::which("python3")) else {
        return;
    };
    let dir = tempdir().unwrap();
    let root = dir.path();
    let info = ye(root, &["start", "--kit", "video-encode"]);
    assert!(info.contains("verify="));
    let code = r#"
from pathlib import Path
from ye_encode import encode
import wave
with wave.open("tone.wav","wb") as f:
    f.setparams((1,2,24000,0,"NONE",""))
    f.writeframes(b"\x00\x10\x00\xf0"*12000)
frames = [bytes([25*n,80,120])*96*64 for n in range(10)]
encode(frames,(96,64),10,"short.mp4",wav="tone.wav",verify="check/tiles.png")
assert Path("check/tiles.png").read_bytes().startswith(b"\x89PNG")
encode(frames,(96,64),10,"silent.mp4",verify=True)
original = Path("short.mp4").read_bytes()
try:
    encode([b"bad"],(96,64),10,"short.mp4",verify=True)
except ValueError:
    assert Path("short.mp4").read_bytes()==original
else:
    raise AssertionError("invalid frame accepted")
import ye_inspect
tiles = Path("check/tiles.png").read_bytes()
def fail(path, preview, view):
    preview.write_bytes(b"bad")
    raise ValueError("failed stream validation")
ye_inspect.video = fail
try:
    encode(frames,(96,64),10,"short.mp4",verify="check/tiles.png")
except ValueError as exc:
    assert str(exc) == "failed stream validation"
else:
    raise AssertionError("unverified video accepted")
assert Path("short.mp4").read_bytes() == original
assert Path("check/tiles.png").read_bytes() == tiles
assert not list(Path("check").glob(".ye-*.png"))
try:
    encode(frames,(96,64),10,"tone.wav",wav="tone.wav")
except ValueError:
    assert Path("tone.wav").read_bytes().startswith(b"RIFF")
else:
    raise AssertionError("audio input overwritten")
assert not list(Path(".").glob(".ye-*.mp4"))
"#;
    fs::write(root.join("build.py"), code).unwrap();
    let out = ye(root, &["run", "--", python.to_str().unwrap(), "build.py"]);
    for fact in [
        "h264 yuv420p 96x64 10 frames",
        "10/1 fps 1s",
        "aac 2ch 48000 Hz",
        "audio peak",
        "tiles.png",
        "no audio",
    ] {
        assert!(out.contains(fact), "{out}");
    }
    let nested = ye(
        root,
        &[
            "run",
            "--",
            env!("CARGO_BIN_EXE_ye"),
            "inspect",
            "short.mp4",
        ],
    );
    assert!(
        nested.contains("10 frames") && nested.contains("audio peak"),
        "{nested}"
    );
}

#[test]
fn relief_masks_use_straight_srgb_for_byte_and_float_pngs() {
    let blender = std::env::var_os("YE_BLENDER")
        .map(std::path::PathBuf::from)
        .or_else(|| which::which("blender").ok());
    let Some(blender) = blender else {
        return;
    };
    let dir = tempdir().unwrap();
    let root = dir.path();
    ye(root, &["start", "--kit", "blender-relief"]);
    let script = r#"
import base64, os, sys
from pathlib import Path
sys.path.insert(0, os.getcwd())
from ye_relief import Artwork
for depth, data in [
    (8, "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNwaDjQAAAEhQIBw1cvNgAAAABJRU5ErkJggg=="),
    (16, "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABEAYAAABPhRjKAAAAEUlEQVR4nGNwcGhoOHCgoQEAEAkEAW6QpiQAAAAASUVORK5CYII="),
]:
    png = Path(f"swatch{depth}.png")
    png.write_bytes(base64.b64decode(data))
    art = Artwork(png)
    actual = (art.rgba[0,0]*255).round().astype(int).tolist()
    assert actual == [64,128,192,128], (depth,actual)
"#;
    fs::write(root.join("probe.py"), script).unwrap();
    let result = Command::new(blender)
        .current_dir(root)
        .args([
            "-b",
            "--factory-startup",
            "--disable-autoexec",
            "-t",
            "3",
            "--python-exit-code",
            "1",
            "-P",
            "probe.py",
        ])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
}

#[test]
fn movie_inspection_counts_decoded_frames_with_and_without_container_totals() {
    if ["ffmpeg", "ffprobe"]
        .iter()
        .any(|p| which::which(p).is_err())
        || (which::which("python").is_err() && which::which("python3").is_err())
    {
        return;
    }
    let dir = tempdir().unwrap();
    let root = dir.path();
    let status = ye(root, &["start", "Make a short video"]);
    assert!(status.contains("audio peak") && status.contains("decoded frame count"));
    for (name, with_audio) in [("test.mp4", true), ("silent.mkv", false)] {
        let mut generator = Command::new("ffmpeg");
        generator.current_dir(root).args([
            "-v",
            "error",
            "-nostdin",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=128x80:duration=1:rate=7",
        ]);
        if with_audio {
            generator.args([
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=1",
                "-c:a",
                "aac",
            ]);
        }
        let result = generator
            .args(["-threads", "1", "-c:v", "mpeg4", name])
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        let png = format!("{name}.png");
        let report = ye(root, &["inspect", name, "--screenshot", &png]);
        assert!(
            report.contains("7 frames") && report.contains("128x80"),
            "{report}"
        );
        assert_eq!(report.contains("audio peak"), with_audio, "{report}");
        assert_eq!(report.contains("no audio"), !with_audio, "{report}");
        assert!(
            fs::read(root.join(png))
                .unwrap()
                .starts_with(b"\x89PNG\r\n\x1a\n")
        );
    }
}
