param(
    [Parameter(Mandatory,ParameterSetName='Sign')][string[]]$Path,
    [Parameter(Mandatory,ParameterSetName='Check')][switch]$CheckOnly,
    [string]$CertificateThumbprint = $env:YE_SIGNING_THUMBPRINT,
    [string]$TimestampServer = $env:YE_TIMESTAMP_SERVER,
    [switch]$PublicRelease
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Security
function Test-YeSignedImage([string]$FileName, [string]$Thumbprint) {
    $bytes = [IO.File]::ReadAllBytes($FileName)
    $header = [BitConverter]::ToInt32($bytes, 60) + 24
    if ([BitConverter]::ToUInt16($bytes, $header) -ne 0x20b) { throw 'Expected a PE32+ binary.' }
    $checksum = $header + 64
    $directory = $header + 112 + 32
    $start = [BitConverter]::ToInt32($bytes, $directory)
    $size = [BitConverter]::ToInt32($bytes, $directory + 4)
    if ($start -lt ($directory + 8) -or $size -lt 8 -or ($start + $size) -ne $bytes.Length) {
        throw 'Invalid signature table.'
    }
    $cms = [System.Security.Cryptography.Pkcs.SignedCms]::new()
    $cms.Decode([byte[]]$bytes[($start + 8)..($bytes.Length - 1)])
    $cms.CheckSignature($true)
    if ($cms.SignerInfos.Count -ne 1 -or $cms.SignerInfos[0].Certificate.Thumbprint -ne $Thumbprint) {
        throw 'Unexpected executable signer.'
    }
    $sha = [Security.Cryptography.SHA256]::Create()
    try {
        $null = $sha.TransformBlock($bytes, 0, $checksum, $null, 0)
        $null = $sha.TransformBlock($bytes, $checksum + 4, $directory - $checksum - 4, $null, 0)
        $null = $sha.TransformBlock($bytes, $directory + 8, $start - $directory - 8, $null, 0)
        $null = $sha.TransformFinalBlock([byte[]]@(), 0, 0)
        $digest = [BitConverter]::ToString($sha.Hash)
        if (!$([BitConverter]::ToString($cms.ContentInfo.Content)).EndsWith("04-20-$digest")) {
            throw 'Authenticode SHA-256 digest mismatch.'
        }
    } finally {
        $sha.Dispose()
    }
}
$local = [string]::IsNullOrWhiteSpace($CertificateThumbprint)
if ($CheckOnly -and !$PublicRelease) { throw 'Use -CheckOnly with -PublicRelease.' }
if ($PublicRelease -and ($local -or !$TimestampServer)) {
    throw 'Public releases require YE_SIGNING_THUMBPRINT and YE_TIMESTAMP_SERVER.'
}
if (!$local -and $CertificateThumbprint -notmatch '^[a-f0-9]{40}$') { throw 'Expected a 40-digit hexadecimal signing certificate thumbprint.' }
$signTool = $null
if ($TimestampServer) {
    $url = [uri]$TimestampServer
    if (!$url.IsAbsoluteUri -or $url.Scheme -notin 'http','https' -or !$url.Host -or $url.UserInfo -or $url.Fragment) {
        throw 'Expected an HTTP or HTTPS timestamp server URL.'
    }
    $signTool = (Get-Command signtool.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1).Source
    if (!$signTool) {
        $kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
        $signTool = Get-ChildItem -Path "$kits\*\x64\signtool.exe" -File -ErrorAction SilentlyContinue |
            Sort-Object { [version]$_.Directory.Parent.Name } -Descending |
            Select-Object -First 1 -ExpandProperty FullName
    }
}
$subject = 'CN=Ye Local Code Signing'
$now = Get-Date
$available = @(Get-ChildItem -Path Cert:\CurrentUser\My -CodeSigningCert | Where-Object {
    $_.HasPrivateKey -and $_.NotBefore -le $now -and $_.NotAfter -gt $now
})
if ($local) {
    $cert = $available | Where-Object { $_.Subject -eq $subject -and $_.Issuer -eq $subject } | Sort-Object NotAfter -Descending | Select-Object -First 1
    if (!$cert) {
        $cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject $subject -FriendlyName 'Ye local builds' -CertStoreLocation Cert:\CurrentUser\My -KeyExportPolicy NonExportable -KeyAlgorithm RSA -KeyLength 3072 -HashAlgorithm SHA256 -NotAfter $now.AddYears(2)
    }
} else {
    $cert = $available | Where-Object { $_.Thumbprint -eq $CertificateThumbprint } | Select-Object -First 1
    if (!$cert) { throw 'Configured code signing certificate is unavailable or expired.' }
    if ($PublicRelease -and ($cert.Issuer -eq $cert.Subject -or !$cert.Verify())) {
        throw 'Public releases require a trusted publisher certificate. A local test certificate cannot be used.'
    }
}
if ($CheckOnly) {
    Write-Output 'Publisher certificate and timestamp configuration verified.'
    return
}
foreach ($item in $Path) {
    $file = Get-Item -LiteralPath $item
    if ($file.PSIsContainer -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $file.Extension -notin '.exe','.ps1') {
        throw 'Expected a regular Windows executable or PowerShell script.'
    }
    if ($signTool) {
        & $signTool sign /sha1 $cert.Thumbprint /fd SHA256 /tr $TimestampServer /td SHA256 $file.FullName
        if ($LASTEXITCODE) { throw "SignTool could not sign and timestamp $($file.Name)." }
    } else {
        $options = @{
            LiteralPath = $file.FullName
            HashAlgorithm = 'SHA256'
            Certificate = $cert
            IncludeChain = 'NotRoot'
        }
        if ($TimestampServer) { $options.TimestampServer = $TimestampServer }
        if ($local) { $options.IncludeChain = 'Signer' }
        $null = Set-AuthenticodeSignature @options
    }
    $signature = Get-AuthenticodeSignature -LiteralPath $file.FullName
    if ($TimestampServer -and !$signature.TimeStamperCertificate) { throw 'Missing Authenticode timestamp.' }
    if ($signature.SignerCertificate.Thumbprint -ne $cert.Thumbprint -or $signature.Status -eq 'HashMismatch') {
        throw "Signature verification failed for $($file.Name)."
    }
    if (!$local -and $signature.Status -ne 'Valid') {
        throw "Publisher certificate verification failed. $($signature.StatusMessage)"
    }
    if ($file.Extension -eq '.exe') { Test-YeSignedImage $file.FullName $cert.Thumbprint }
    if ($local) { Write-Warning 'Local signature only. Public releases require a trusted code signing certificate.' }
    [PSCustomObject]@{
        File = $file.Name
        Signer = $cert.Thumbprint
        Trust = $signature.Status.ToString()
        SHA256 = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash
    }
}
