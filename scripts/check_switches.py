import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

binary = Path(sys.argv[1]).resolve(strict=True)
with tempfile.TemporaryDirectory() as folder:
    root = Path(folder)
    shortcuts = root / ".local/bin"
    executable = root / ".cargo/bin/ye.exe"
    executable.parent.mkdir(parents=True)
    shutil.copyfile(binary,executable)
    old = "Use `rtk git status` for noisy worktrees and `brief-log <file>` for verbose logs on Windows."
    files = {
        root/".codex/AGENTS.md": ("before\r\n"+old+" after\r\n").encode(),
        root/".claude/CLAUDE.md": ("prefix\n"+old+" keep this\n").encode("utf-8-sig"),
        shortcuts/"rtk.cmd": b"@echo original rtk %*\r\n",
        shortcuts/"brief-log.cmd": b"@echo original brief %*\r\n"
    }
    for file,data in files.items():
        file.parent.mkdir(exist_ok=True,parents=True)
        file.write_bytes(data)
    env = dict(os.environ,USERPROFILE=folder,YE_HOME=str(root/"state"),PATH=str(shortcuts)+os.pathsep+os.environ["PATH"])
    for key in ["YE_ROUTE_ALLOW","YE_ROUTE_EXCLUDE","YE_SESSION_HOME","CODEX_HOME","CLAUDE_CONFIG_DIR"]:
        env.pop(key,None)
    def call(*args,code=0,command=executable):
        p=subprocess.run([command,*args],cwd=root,env=env,capture_output=True,timeout=10)
        if p.returncode!=code:
            raise RuntimeError((args,p.returncode,p.stdout[:500],p.stderr[:500]))
        return p.stdout.decode().strip()
    def require(flag):
        if not flag:
            raise RuntimeError("switch assertion failed")
    call("on","--link")
    call("on")
    require("ye status" in (root/".codex/AGENTS.md").read_text())
    require("original rtk" in call("native","--","rtk","--version"))
    require("original rtk" in call("route","--agent","--","rtk","git","branch"))
    log=root/"space log.txt"
    log.write_text("hello")
    require(call("route","--agent","--","brief-log",str(log))=="hello")
    log.write_text("hello",encoding="utf-16")
    require("original brief" in call("route","--agent","--","brief-log",str(log)))
    call("off","git","logs,search")
    require(all(f.read_bytes()==data for f,data in files.items() if f.suffix==".cmd"))
    require("ye status" not in (root/".codex/AGENTS.md").read_text())
    require("ye read" in (root/".claude/CLAUDE.md").read_text())
    require("native fallback" in call("route","--agent","--plan","--","git","status"))
    previous=call("switches")
    call("off","read","invalid",code=2)
    require(call("switches")==previous)
    call("on","git","logs")
    require("ye status" in call("route","--agent","--plan","--","rtk","git","status"))
    call("off","claude")
    require((root/".claude/CLAUDE.md").read_bytes()==files[root/".claude/CLAUDE.md"])
    call("off")
    require(all(f.read_bytes()==data for f,data in files.items()))
    for key in ["CODEX_THREAD_ID","CODEX_SESSION_ID","CODEX_TOOL_CALL_ID","CLAUDECODE","CLAUDE_CODE_ENTRYPOINT","CLAUDE_CODE_SESSION_ID"]:
        env.pop(key,None)
    log.write_text("hello")
    require("hello" in call("read",str(log)))
    for key in ["CODEX_THREAD_ID","CLAUDECODE"]:
        env[key]="1"
        call("switches")
        result=subprocess.run([executable,"read",str(log)],cwd=root,env=env,capture_output=True,timeout=10)
        require(result.returncode==2 and b"Use native tools" in result.stderr and not result.stdout)
        require("Use native tools" in call("--json","read",str(log),code=2))
        call("on","all")
        require("hello" in call("read",str(log)))
        call("off","all")
        env.pop(key)
    call("on","logs")
    require("ye compact" in (root/".codex/AGENTS.md").read_text())
    require("ye status" not in (root/".codex/AGENTS.md").read_text())
    require((shortcuts/"rtk.cmd").read_bytes()==files[shortcuts/"rtk.cmd"])
    call("on")
    changed=root/".codex/AGENTS.md"
    changed.write_bytes(changed.read_bytes()+b"another rule")
    call("off")
    require(changed.read_bytes()==files[changed]+b"another rule")
    print("Switches, fallback, isolation, user edits and byte restoration passed")
