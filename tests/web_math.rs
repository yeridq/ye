use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

fn ye(root: &Path, args: &[&str]) -> String {
    let result = Command::new(env!("CARGO_BIN_EXE_ye"))
        .current_dir(root)
        .args(["--no-store"])
        .args(args)
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    String::from_utf8(result.stdout).unwrap()
}

#[test]
fn exact_tasks_require_explicit_python_work_and_respect_scope() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let task = "Solve these number theory exercises with exact arithmetic. Provide runnable code in work.py.";
    fs::write(root.join("TASK.md"), task).unwrap();
    for unrelated in [
        "Solve an arithmetic exercise.",
        "Calculate an exact rational answer.",
        "Solve with exact arithmetic by reading inputs.py",
        "Write an inexact arithmetic Python program.",
        "Solve with exact integers. Provide an outline. Don't use Python code.",
        "Write a Python script to archive folders",
        "Solve with exact arithmetic. Provide Python code. No extra files.",
        "Calculate with exact arithmetic. Write solver.py. No helpers.",
        "Explain exact arithmetic in a Python script",
        "Solve with exact arithmetic. Write Python code. Read-only.",
    ] {
        assert!(
            ye(root, &["start", "--plan", unrelated]).contains("No compatible"),
            "{unrelated}"
        );
    }
    assert!(
        ye(
            root,
            &["codex", "--dry-run", "-f", "TASK.md", "--trust-project"]
        )
        .contains("python-exact")
    );
    assert!(
        !ye(
            root,
            &[
                "codex",
                "--dry-run",
                "-f",
                "TASK.md",
                "--",
                "-s",
                "read-only"
            ]
        )
        .contains("python-exact")
    );
    assert!(ye(root, &["start", "-b", "256", "-f", "TASK.md"]).contains("No kit installed"));
    assert!(!root.join("ye_exact.py").exists());
    fs::write(root.join("ye_exact.py"), "local code").unwrap();
    assert!(ye(root, &["start", task]).contains("No kit installed"));
    assert_eq!(
        fs::read_to_string(root.join("ye_exact.py")).unwrap(),
        "local code"
    );
}

#[test]
fn exact_batch_preserves_fractions_and_reports_all_errors_before_writing() {
    let Ok(py) = which::which("python").or_else(|_| which::which("python3")) else {
        return;
    };
    let dir = tempdir().unwrap();
    let root = dir.path();
    let report = ye(
        root,
        &[
            "start",
            "Write Python code for exact arithmetic in a matrix exercise.",
        ],
    );
    assert!(
        report.contains("python-exact installed") && report.contains("batch("),
        "{report}"
    );
    let program = r#"
from fractions import Fraction as F
from pathlib import Path
from ye_exact import batch, det, matpow, solve
from itertools import permutations
from random import Random
r=Random(609)
for p in (1,2,17,257,10**9+33,2**80+1):
    for size in (12,17):
        a=[[r.randrange(-3*p,3*p+1) for j in range(size)] for i in range(size)]
        a[0]=[p-1]*size
        x=[[int(i==j) for j in range(size)] for i in range(size)]
        for _ in range(5):
            x=[[sum(v*w for v,w in zip(row,col))%p for col in zip(*a)] for row in x]
        assert x==matpow(a,5,p)
assert det([])==1 and det([[4,2],[8,4]])==0
assert det([[F(1,3),1],[1,F(3,2)]])==F(-1,2)
assert solve([[0,3],[2,1]],[1,2])==[F(5,6),F(1,3)]
assert matpow([[2,1],[0,3]],4,11)==[[5,10],[0,4]]
assert matpow([[5]],0,1)==[[0]] and matpow([[F(2,3)]],3)==[[F(8,27)]]
for n in range(1,6):
    import math
    for i in range(15):
        a=[[r.randrange(-4,5) for j in range(n)] for k in range(n)]
        val=sum((-1)**sum(u>v for j,u in enumerate(p) for v in p[j+1:])*math.prod(a[j][k] for j,k in enumerate(p)) for p in permutations(range(n)))
        assert det(a)==val
        b=[r.randrange(-5,6) for j in range(n)]
        if val:
            sol=solve(a,b)
            assert all(sum(x*y for x,y in zip(sol,row))==z for row,z in zip(a,b))
for test in [lambda: solve([[0]],[1]),lambda: det([[1,2]]),lambda: solve([[1]],[.5]),lambda: matpow([[3]],-2)]:
    try: test()
    except ValueError: pass
    else: raise AssertionError("bad inputs accepted")
p=Path('values.json')
assert batch([lambda: F(5,2),lambda:'001',lambda:42],output=p)==["5/2","001","42"]
assert p.read_text().strip()=='["5/2", "001", "42"]'
def one(): raise AssertionError("first issue")
def two(): return 1//0
batch([one, lambda: .8, two],output=p)
"#;
    fs::write(root.join("checks.py"), program).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_ye"))
        .current_dir(root)
        .args(["--no-store", "run", "--"])
        .arg(py)
        .arg("checks.py")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8_lossy(&out.stdout);
    for term in [
        "case 1",
        "case 2",
        "case 3",
        "first issue",
        "ZeroDivisionError",
        "checks.py:",
    ] {
        assert!(text.contains(term), "{term} {text}");
    }
    assert_eq!(
        fs::read_to_string(root.join("values.json")).unwrap().trim(),
        r#"["5/2", "001", "42"]"#
    );
}

#[test]
fn one_pixel_lines_accept_color_and_optional_opacity() {
    if which::which("node").is_err() {
        return;
    }
    let dir = tempdir().unwrap();
    let root = dir.path();
    ye(root, &["start", "--kit", "node-http"]);
    let script = r#"
const assert = require("node:assert/strict")
const raster = require("./raster.cjs")
for (const color of ["ffc6c1", [230,40,20], new Uint8Array([80,100,20])]) {
  for (const alpha of [[],[0],[0.35],[1]]) {
    const a=raster(48,32), b=raster(48,32)
    a.line(1,1,46,25,color,...alpha)
    b.line(1,1,46,25,1,color,...alpha)
    assert.deepEqual(a.pixels,b.pixels)
    assert.equal(a.pixels.some(Boolean),alpha[0]!==0)
  }
}
const g = raster(32,32)
assert.throws(()=>g.line(1,1,9,9,3),/Missing color/)
assert.throws(()=>g.line(1,1,9,9,"bad"),/Invalid color/)
assert.throws(()=>g.line(1,1,9,9,"ffee33",2),/Invalid color/)
"#;
    let out = Command::new("node")
        .current_dir(root)
        .args(["-e", script])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn json_sites_check_assets_and_routes_in_one_process() {
    if which::which("node").is_err() {
        return;
    }
    let dir = tempdir().unwrap();
    let root = dir.path();
    let report = ye(
        root,
        &[
            "start",
            "Create a Node website with a JSON API at /api/notes.",
        ],
    );
    assert!(
        report.contains("site(module") && report.contains("node server.js --check"),
        "{report}"
    );
    fs::create_dir_all(root.join("public/nested")).unwrap();
    fs::write(root.join("public/index.html"), "<h1>Example</h1>").unwrap();
    fs::write(root.join("public/nested/file name.txt"), "Test").unwrap();
    let program = r#"
const {site,checking,fail}=require("./http.cjs")
if(!checking) throw Error('Expected check mode')
let value
site(module, {
  'POST /api/notes': data => {
    if(!data || !data.label) fail(422,'Label required')
    value=data
    return {id:'a b'}
  },
  'GET /api/notes/:id': (_, {id}, url) => {
    if(id!=='a b'||!value) fail(404,'Missing')
    return {...value,tag:url.searchParams.get('tag')}
  },
  'GET /api/notes/all': ()=>[value],
  'DELETE /api/notes/:id': (_, {id}) => {
    if(!value||id!=='a b') fail(404)
    value=null
  }
},async (call,assert)=>{
  const item=await call('POST /api/notes',{label:'hi'})
  const url='/api/notes/'+encodeURIComponent(item.id)
  assert.deepEqual(await call('GET '+url+'?tag=ok'),{label:'hi',tag:'ok'})
  assert.deepEqual(await call('GET /api/notes/all'),[{label:'hi'}])
  await call('POST /api/notes',{},422)
  await call('DELETE '+url)
  await call('DELETE '+url,undefined,'4xx')
  await call('GET /api/missing',undefined,404)
  await call('DELETE '+url,'4xx')
  await call('GET /api/missing',404)
  await assert.rejects(call('GET /api/missing',200),/expected 200/)
  await assert.rejects(call('POST /api/notes',{},200),/expected 200/)
})
"#;
    let file = root.join("server.js");
    let client = root.join("public/app.js");
    fs::write(&client, "throw new Error('client must not execute')").unwrap();
    fs::write(&file, program).unwrap();
    let run = || {
        Command::new("node")
            .current_dir(root)
            .args(["server.js", "--check", "public/app.js"])
            .output()
            .unwrap()
    };
    let ok = run();
    assert!(ok.status.success(), "{ok:?}");
    assert!(
        String::from_utf8_lossy(&ok.stdout).contains("files 3 · API checks 9 · scripts parsed 1")
    );
    fs::write(&client, "function (").unwrap();
    let broken = run();
    assert!(
        !broken.status.success() && String::from_utf8_lossy(&broken.stderr).contains("SyntaxError"),
        "{broken:?}"
    );
    fs::write(&client, "const n=3").unwrap();
    fs::write(&file, program.replace("{},422", "{},410")).unwrap();
    let bad = run();
    assert!(
        !bad.status.success() && String::from_utf8_lossy(&bad.stderr).contains("got 422"),
        "{bad:?}"
    );
    fs::remove_file(root.join("public/index.html")).unwrap();
    let missing = run();
    assert!(
        !missing.status.success()
            && String::from_utf8_lossy(&missing.stderr).contains("Missing public/index.html"),
        "{missing:?}"
    );
}
