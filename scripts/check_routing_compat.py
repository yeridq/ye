import os
import subprocess
import sys
import tempfile
from pathlib import Path

binary = Path(sys.argv[1]).resolve(strict=True)
with tempfile.TemporaryDirectory() as folder:
    root = Path(folder)
    env = dict(os.environ, YE_NO_STORE="1")
    for key in ["YE_ROUTE_ALLOW", "YE_ROUTE_EXCLUDE", "YE_ROUTE_POLICY", "YE_SESSION_HOME"]:
        env.pop(key, None)
    env["YE_HOME"] = str(root / "state")

    def capture(args, data=None):
        p = subprocess.run(args, cwd=root, env=env, input=data, capture_output=True, timeout=30)
        return p.returncode, p.stdout, p.stderr

    subprocess.run(["git", "init", "-q"], cwd=root, check=True)
    nested = root / "nested"
    nested.mkdir()
    source = nested / "file with spaces.txt"
    source.write_bytes(b"alpha\r\nbeta\r\n" * 1500)
    checked = root / "check me.txt"
    checked.write_bytes(b"staged  \n")
    subprocess.run(["git", "add", checked.name], cwd=root, check=True)
    checked.write_bytes(b"unstaged  \n")
    cases = [
        (["git","status","--porcelain=v1"],None),
        (["git","status","--porcelain=v2","-z","-uall"],None),
        (["git","diff","--check","--",checked.name],None),
        (["git","diff","--check","--staged"],None),
        (["git","-C","nested","diff","--cached","--check"],None),
        (["git","diff","--check","--","nested"],None),
        (["rg","-F","alpha",source.name],None),
        (["rg","-F","alpha",str(source)],None),
        (["rg","-F","absent",str(source)],None),
        (["rg","-F","alpha","-"],source.read_bytes()),
        (["node","-e","process.stdin.pipe(process.stdout)"],bytes(range(256))*1024),
        (["node","-e",'process.stdout.write(JSON.stringify(process.argv.slice(1)));process.stderr.write("error");process.exitCode=27',"","a b",'q"r',"--json"],None),
    ]
    for args, data in cases:
        expected = capture(args,data)
        for prefix in [[binary,"route","--"],[binary,"native","--"]]:
            if capture([*prefix,*args],data) != expected:
                raise RuntimeError((prefix,args))
        if args[0]=="git" and capture([binary,*args]) != expected:
            raise RuntimeError(args)
    print(f"{2 * len(cases) + sum(args[0] == 'git' for args, _ in cases)} native comparisons passed")
