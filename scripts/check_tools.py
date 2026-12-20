import gzip
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, HTTPServer
from zipfile import ZipFile


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        body = b'{"result":"fixture"}'
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


def exercise(ye, work, port):
    failures = []
    seen = set()
    empty = work / "empty-path"
    empty.mkdir()
    env = {**os.environ, "PATH": str(empty), "YE_HOME": str(work / "state")}
    data = "one:1\ntwo:2\none:3\n"
    url = f"http://127.0.0.1:{port}/"
    pid = str(os.getpid())
    (work / "a b.txt").write_text(data, encoding="utf-8")
    (work / "package.json").write_text('{"scripts":{"demo":"node -p 40+2"}}', encoding="utf-8")
    (work / "demo.ts").write_text("const result: number = 40 + 2; console.log(result)", encoding="utf-8")
    (work / "a.gz").write_bytes(gzip.compress(data.encode()))
    with ZipFile(work / "a.zip", "w") as archive:
        archive.writestr("a.txt", data)

    def check(name, *args, stdin="", expect=None, shell=None):
        seen.add(name)
        route = ["tool", name] if name in {"find", "read", "test"} else [name]
        if shell:
            route = ["shell", "bash", shell]
        try:
            result = subprocess.run(
                [ye, "--no-store", *route, *args],
                input=stdin.encode(),
                capture_output=True,
                cwd=work,
                env=env,
                timeout=30,
            )
            output = (result.stdout + result.stderr).decode("utf-8", "replace")
            if result.returncode or (expect is not None and expect not in output):
                failures.append(f"{name} exit {result.returncode} {output[:300]}")
        except subprocess.TimeoutExpired:
            failures.append(f"{name} timed out")

    check("grep", "^two", "a b.txt", expect="two:2")
    check("cut", "-d:", "-f2", stdin=data, expect="2")
    check("head", "-n", "1", stdin=data, expect="one:1")
    check("tail", "-n", "1", stdin=data, expect="one:3")
    check("npm", "run", "demo", expect="42")
    check("sed", "-n", "2p", stdin=data, expect="two:2")
    check("cd", shell="cd empty-path && pwd", expect="/empty-path")
    check("python", "-c", "print(2+3)", expect="5")
    check("npx", "tsx", "demo.ts", expect="42")
    check("cat", "a b.txt", expect="two:2")
    check("echo", "yes", expect="yes")
    check("date", "+%Y", expect="20")
    check("ls", "-1", expect="a b.txt")
    check("bash", "-c", "echo yes", expect="yes")
    check("awk", "-F:", "{print $2}", stdin=data, expect="3")
    check("tr", "a-z", "A-Z", stdin=data, expect="TWO")
    check("[", "1", "-lt", "2", "]")
    check("nohup", str(ye), "--version")
    for _ in range(100):
        if (work / "nohup.out").exists() and (work / "nohup.out").stat().st_size:
            break
        time.sleep(0.01)
    if not (work / "nohup.out").exists() or b"ye " not in (work / "nohup.out").read_bytes():
        failures.append("nohup did not write output")
    check("ping", "-n", "1", "127.0.0.1")
    check("timeout", "4", "echo", "yes", expect="yes")
    check("wc", "-l", stdin=data, expect="3")
    check("node", "-p", "2+3", expect="5")
    check("sleep", "0")
    check("ps", "-ef", expect="PID")
    check("tee", "tee.txt", stdin=data, expect="two:2")
    check("break", shell="for n in 1 2; do echo $n; break; done", expect="1")
    check("sort", "-u", stdin=data, expect="two:2")
    check("kill", "-l", expect="TERM")
    check("seq", "3", expect="3")
    check("powershell", "-NoProfile", "-Command", "2+3", expect="5")
    check("cp", "a b.txt", "copy.txt")
    check("printf", "%s", "OK", expect="OK")
    check("uniq", "-c", stdin=data, expect="one:1")
    check("rm", "copy.txt")
    check("basename", "a/b.txt", expect="b.txt")
    check("git", "init", "native-repo", expect="native-repo")
    check("stat", "a b.txt", expect="a b.txt")
    check("continue", shell="for n in 1 2; do [ $n = 1 ] && continue; echo $n; done", expect="2")
    check("mkdir", "dir")
    check("time", "true", expect="real")
    check("paste", "-s", stdin=data, expect="two:2")
    check("bc", stdin="6*7\n", expect="42")
    check("find", ".", "-name", "*.txt", expect="a b.txt")
    check("curl", "-fsS", url, expect="fixture")
    check("mv", "tee.txt", "dir/moved.txt")
    check("pkill", "-l", expect="TERM")
    check("true")
    check("tasklist", "/FI", "PID eq " + pid, expect=pid)
    check("wmic", "process", "where", "ProcessId=" + pid, "get", "ProcessId", expect=pid)
    check("fold", "-w", "3", stdin=data, expect="two")
    check("od", "-An", "-tx1", stdin="A", expect="41")
    check("test", "-f", "dir/moved.txt")
    check("zcat", "a.gz", expect="two:2")
    check("xxd", "-p", stdin="A", expect="41")
    check("eval", "echo $((2+3))", expect="5")
    check("read", "value", stdin="yes\n")
    check("unzip", "-p", "a.zip", "a.txt", expect="two:2")
    check(":")
    check("file", "a b.txt", expect="text")
    check("set", "--", "one", "two")
    check("df", ".", expect="Filesystem")
    check("du", "-a", ".", expect="a b.txt")
    check("xargs", "echo", stdin="one two", expect="one two")
    check("Select-Object", "-First", "1", stdin=data, expect="one:1")
    check("ForEach-Object", "-MemberName", "ToUpper", stdin=data, expect="TWO")
    check("Select-String", "-Pattern", "two", stdin=data, expect="two:2")
    check("Start-Sleep", "-Milliseconds", "1")
    check("Get-Content", "a b.txt", expect="two:2")
    check("Invoke-RestMethod", "-Uri", url, expect="fixture")
    check("Where-Object", "-Property", "Length", "-GT", "2", stdin=data, expect="two:2")
    check("Resolve-Path", "a b.txt", expect="a b.txt")
    check("Get-NetTCPConnection", "-LocalPort", str(port), expect=str(port))
    check("New-Object", "System.Text.StringBuilder")
    check("Out-Null", stdin=data)
    check("Get-ChildItem", "-Name", expect="a b.txt")
    check("Get-Process", "-Id", pid)
    check("Format-Table", stdin=data, expect="one:1")
    check("Get-CimInstance", "-ClassName", "Win32_OperatingSystem", "-Property", "BuildNumber", expect="BuildNumber")
    check("Start-Process", "-FilePath", str(ye), "-ArgumentList", "--version", "-WindowStyle", "Hidden", "-Wait", "-PassThru", expect='"ExitCode":0')
    check("Sort-Object", "-Descending", stdin=data, expect="two:2")
    check("ConvertTo-Json", "-Compress", stdin=data, expect='"two:2"')
    check("Measure-Object", "-Line", stdin=data, expect="3")
    check("Get-Location", expect=work.name)
    check("Out-String", stdin=data, expect="two:2")
    check("Test-Path", "a b.txt", expect="True")
    check("Get-Date", "-Format", "yyyy", expect="20")
    check("Join-Path", ".", "a.txt", expect="a.txt")
    check("Get-Item", "a b.txt", expect="a b.txt")
    check("Set-Content", "-LiteralPath", "new.txt", "-Value", "fixture")
    check("ConvertFrom-Json", stdin='{"key":"fixture"}', expect="fixture")
    check("Remove-Item", "-LiteralPath", "new.txt")
    check("Split-Path", "-Leaf", "dir/moved.txt", expect="moved.txt")
    check("ffmpeg", "-version", expect="ye ffmpeg")
    check("Set-Location", "dir")
    check("Invoke-WebRequest", "-UseBasicParsing", "-Uri", url, expect="fixture")
    check("Group-Object", stdin=data, expect="two:2")
    check("Format-List", stdin=data, expect="two:2")
    check("Stop-Process", "-Id", pid, "-WhatIf")
    check("Get-PSDrive", "-Name", work.drive.rstrip(":"))
    check("Copy-Item", "-LiteralPath", "a b.txt", "-Destination", "dest.txt")
    check("Get-Command", "-Name", "Get-Date", expect="Get-Date")
    check("Get-FileHash", "dest.txt", expect="SHA256")
    check("New-Item", "-Path", "ops", "-ItemType", "Directory", expect="ops")
    check("Add-Content", "-Path", "ops/one", "-Value", "test")
    check("Move-Item", "-Path", "ops/one", "-Destination", "ops/two")
    check("Rename-Item", "-LiteralPath", "ops/two", "-NewName", "renamed", "-PassThru", expect="renamed")
    check("Get-ItemProperty", "-Path", "ops/renamed", "-Name", "Name", expect="renamed")
    check("Write-Output", "abc", expect="abc")
    check("Out-File", "-FilePath", "ops/three", stdin="abc\n")
    check("Tee-Object", "-FilePath", "ops/four", stdin="abc\n", expect="abc")
    check("Export-Csv", "-Path", "ops/c.csv", stdin='[{"name":"alpha"}]')
    check("Import-Csv", "-Path", "ops/c.csv", expect="alpha")
    if len(seen) != 112 or not (work / "dest.txt").is_file() or (work / "new.txt").exists():
        failures.append("unexpected command count or file state")
    for failure in failures:
        print(failure)
    print(f"{len(seen)} commands exercised, {len(failures)} failures")
    return bool(failures)


if __name__ == "__main__":
    if os.name != "nt":
        sys.exit("The full tool inventory requires Windows")
    binary = Path(sys.argv[1] if len(sys.argv) > 1 else shutil.which("ye")).resolve(strict=True)
    with tempfile.TemporaryDirectory() as temp, HTTPServer(("127.0.0.1", 0), Handler) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            sys.exit(exercise(binary, Path(temp), server.server_port))
        finally:
            server.shutdown()
            thread.join()
