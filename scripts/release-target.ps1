function Get-YeReleaseDestination([string]$Repository) {
    $target = gh api "repos/$Repository" | ConvertFrom-Json
    if ($LASTEXITCODE -or $target.full_name -cne $Repository -or $target.archived -ne $false -or $target.private -isnot [bool]) {
        throw 'Verify the release repository name, access token and archive status.'
    }
    if ($target.private -and $Repository -cne 'yeridq/ye') { throw 'Custom update feeds require a public repository.' }
    return $target
}

function Confirm-YeOfficialInstaller($Destination, [string]$Tag, [string]$Installer, [string]$Checksum) {
    $repo = $Destination.full_name
    if ($Destination.private) {
        $release = gh api "repos/$repo/releases/latest" | ConvertFrom-Json
        if ($LASTEXITCODE) { throw 'Could not read private release metadata.' }
    } else {
        $release = Invoke-RestMethod -Uri "https://api.github.com/repos/$repo/releases/latest" -TimeoutSec 30
    }
    $update = @($release.assets)
    if ($release.draft -ne $false -or $release.prerelease -ne $false -or $release.tag_name -cne $Tag -or $update.Count -ne 1 -or
        $update[0].name -cne 'Ye-Setup.exe' -or $update[0].state -cne 'uploaded' -or
        $update[0].digest -ne "sha256:$Checksum" -or $update[0].size -ne (Get-Item -LiteralPath $Installer).Length -or
        $update[0].browser_download_url -cne "https://github.com/$repo/releases/download/$Tag/Ye-Setup.exe") {
        throw 'GitHub asset metadata does not match the Windows installer.'
    }
    if ($Destination.private) {
        $download = Join-Path ([IO.Path]::GetTempPath()) ("ye-download-" + [guid]::NewGuid().ToString('N'))
        try {
            gh release download $Tag --repo $repo --pattern Ye-Setup.exe --output $download
            if ($LASTEXITCODE -or (Get-FileHash -LiteralPath $download -Algorithm SHA256).Hash -ne $Checksum) {
                throw 'Private installer download failed verification.'
            }
        } finally {
            [IO.File]::Delete($download)
        }
    }
}
