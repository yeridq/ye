param(
    [ValidateSet('plan','enable','disable')]
    [string]$Action = 'plan',
    [ValidateSet('codex','claude')]
    [string]$Agent = 'codex',
    [string]$Directory
)
$ErrorActionPreference = 'Stop'
if (!$Directory) {
    $Directory = if ($Agent -eq 'codex') { Join-Path $HOME '.codex' } else { Join-Path $HOME '.claude' }
}
$name = if ($Agent -eq 'codex') { 'AGENTS.md' } else { 'CLAUDE.md' }
$file = Join-Path ([IO.Path]::GetFullPath($Directory)) $name
$utf8 = [Text.UTF8Encoding]::new($false,$true)
$block = [IO.File]::ReadAllText((Join-Path $PSScriptRoot 'routing.md'),$utf8).Trim().Replace("`r`n","`n")
$exists = Test-Path -LiteralPath $file -PathType Leaf
if ($exists -and ((Get-Item -LiteralPath $file).Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'Refusing linked instruction file' }
$original = if ($exists) { $utf8.GetString([IO.File]::ReadAllBytes($file)) } else { '' }
$prefix = "`n`n"
$managed = $prefix + $block + "`n"
$found = $original.Contains($managed)
if ($Action -eq 'plan') {
    Write-Output "$file enabled=$found"
    Write-Output $block
    return
}
if (!$found -and $original.Contains('## Ye managed routing')) { throw 'Ye instructions differ from this package. Review them manually.' }
if ($Action -eq 'enable') {
    if ($found) { return }
    $null = [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($file))
    $updated = $original + $managed
} else {
    if (!$found) { return }
    $updated = $original.Replace($managed,'')
}
$stage = "$file.$([guid]::NewGuid().ToString('N')).tmp"
try {
    [IO.File]::WriteAllText($stage,$updated,$utf8)
    if ($exists) {
        if ($utf8.GetString([IO.File]::ReadAllBytes($file)) -cne $original) { throw 'Instructions changed during update' }
        [IO.File]::Replace($stage,$file,"$stage.bak")
        Remove-Item -LiteralPath "$stage.bak"
    } else {
        [IO.File]::Move($stage,$file)
    }
} finally {
    if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage }
}
