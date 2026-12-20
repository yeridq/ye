# Run under Windows PowerShell 5.1 and PowerShell 7 with a release build.
param([string]$Exe = "$PSScriptRoot\..\target\release\ye.exe")
$ErrorActionPreference = 'Stop'
$exePath = (Resolve-Path -LiteralPath $Exe).Path
$dir = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ("ye-windows-" + [guid]::NewGuid().ToString('N')))
$oldHome = $env:YE_HOME
$oldEncoding = [Console]::OutputEncoding
$utf8 = [Text.UTF8Encoding]::new($false)
$env:YE_HOME = Join-Path $dir.FullName 'private'
$env:YE_TEST_EXE = $exePath
Push-Location -LiteralPath $dir.FullName
try {
    [Console]::OutputEncoding = $utf8
    $name = "test $([char]0x2603).txt"
    [IO.File]::WriteAllText((Join-Path $dir.FullName $name), "first\line\one`r`n$name", $utf8)
    $spec = '[["read","' + $name + '","2"],["find","-i","^FIRST","' + $name + '"]]'
    [IO.File]::WriteAllText((Join-Path $dir.FullName 'spec.json'), $spec, $utf8)
    $a = & $exePath --json batch -f spec.json | ConvertFrom-Json
    if ($LASTEXITCODE -or !$a.items[0].text.Contains($name) -or !$a.items[1].text.Contains('first\line')) { throw 'Unicode batch file or regular expression failed' }
    $b = '[["files","txt"]]' | & $exePath batch --json | ConvertFrom-Json
    if ($LASTEXITCODE -or !$b.items[0].text.Contains($name)) { throw 'pipeline failed' }
    $argv = @('node','-e','console.log(JSON.stringify(process.argv.slice(1)))','two words','','a"b','--flag',$name)
    [IO.File]::WriteAllText((Join-Path $dir.FullName 'args.json'),(ConvertTo-Json -InputObject $argv -Compress),$utf8)
    $actual = & $exePath run --no-store --raw --argv-file args.json | ConvertFrom-Json
    if ($LASTEXITCODE -or $actual.Length -ne 5 -or $actual[1] -ne '' -or $actual[2] -ne 'a"b' -or $actual[4] -ne $name) { throw 'argv round trip failed' }
    $probe = @'
const {spawnSync} = require('node:child_process')
const {strict: assert} = require('node:assert')
const run = (...args) => spawnSync(process.env.YE_TEST_EXE, args, {maxBuffer:32*1024*1024, timeout:20000})
const script = "const buf = Buffer.alloc(65536, 65); buf[0]=255;buf[1]=0;for (let i=0;i<48;i++){process.stdout.write(buf);process.stderr.write(buf)};process.exitCode=33"
const r=run("run","--store","--json","--",process.execPath,"-e",script)
assert.equal(r.status,33)
const id=JSON.parse(r.stdout).run
const full=run("errors",id,"--raw")
const block=Buffer.alloc(65536,65)
block[0]=255;block[1]=0
const bytes=Buffer.concat(Array(48).fill(block))
assert.ok(full.stdout.equals(bytes) && full.stderr.equals(bytes))
const live=run("run","--no-store","--raw","--",process.execPath,"-e",script)
assert.equal(live.status,33)
assert.ok(live.stdout.equals(bytes) && live.stderr.equals(bytes))
const latest=run("last","--failed","--raw")
assert.equal(latest.status,0)
assert.ok(latest.stdout.equals(bytes) && latest.stderr.equals(bytes))
const streamed=run("errors",id,"--stream","stderr","--raw","--lines","1")
assert.ok(streamed.stdout.equals(bytes) && streamed.stderr.length===0)
const clipped=run("run","--store","--json","--",process.execPath,"-e","process.stdout.write(Buffer.alloc(17*1024*1024,120))")
const saved=JSON.parse(clipped.stdout)
assert.equal(saved.truncated,true)
assert.match(saved.text,/INCOMPLETE CAPTURE/)
const partial=JSON.parse(run("last","--json","-L","1","-b","256").stdout)
assert.equal(partial.truncated,true)
assert.ok(partial.text.includes("INCOMPLETE CAPTURE") && partial.run===saved.run)
const out=run("run","--no-store","--raw","--",process.execPath,"-e","console.log(JSON.stringify(process.argv.slice(1)))","two words","","q\"r","a\\b","--flag")
assert.deepEqual(JSON.parse(out.stdout),["two words","","q\"r","a\\b","--flag"])
'@
    [IO.File]::WriteAllText((Join-Path $dir.FullName 'streams.cjs'),$probe,$utf8)
    node.exe streams.cjs
    if ($LASTEXITCODE) {throw 'stream capture or literal arguments failed'}
    $start = [Diagnostics.ProcessStartInfo]::new()
    $start.FileName = $exePath
    $start.Arguments = '--no-store tool --session'
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardInput = $true
    $start.RedirectStandardOutput = $true
    $worker = [Diagnostics.Process]::Start($start)
    try {
        $start.Arguments = '--no-store sleep 0.5'
        foreach ($round in 0..5) {
            $short = [Diagnostics.Process]::Start($start)
            try {
                $worker.StandardInput.WriteLine('{"args":["ye","watch","--pid","' + $PID + '","--pid","' + $short.Id + '","-t","5"]}')
                $line = $worker.StandardOutput.ReadLineAsync()
                if (!$line.Wait(8000)) { throw 'Process watch did not complete' }
                $row = $line.Result | ConvertFrom-Json
                if ($row.code -ne 0 -or !$row.out.Contains("pid $($short.Id) exited")) { throw 'Wrong watched process' }
            } finally {
                $short.Dispose()
            }
            $worker.Refresh()
            if (!$round) { $initial = $worker.HandleCount }
        }
        if ($worker.HandleCount -gt $initial + 2) { throw 'Completed watches retained process handles' }
    } finally {
        $worker.StandardInput.Close()
        if (!$worker.WaitForExit(6000)) { $worker.Kill() }
        $worker.Dispose()
    }
    "PowerShell $($PSVersionTable.PSVersion) passed Unicode, JSON, stdin, arguments, binary replay, stream cap"
} finally {
    Pop-Location
    [Console]::OutputEncoding = $oldEncoding
    $env:YE_HOME = $oldHome
    Remove-Item Env:YE_TEST_EXE -ErrorAction SilentlyContinue
    $resolved = Get-Item -LiteralPath $dir.FullName
    if ($resolved.Parent.FullName -eq [IO.Path]::GetTempPath().TrimEnd('\') -and $resolved.Name -match '^ye-windows-[a-f0-9]{32}$') {
        Remove-Item -LiteralPath $resolved.FullName -Recurse -Force
    }
}
