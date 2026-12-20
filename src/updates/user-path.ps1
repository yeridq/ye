$ErrorActionPreference = 'Stop'
function Get-YeUpdatedPath($Raw, $Folder, $Action) {
    $parts = [Collections.Generic.List[string]]::new()
    if ($raw) { $parts.AddRange([string[]]($raw.Split(';'))) }
    if ($Action -in 'add','preview','repair') {
        for ($index = $parts.Count - 1; $index -ge 0; $index--) {
            $entry = [Environment]::ExpandEnvironmentVariables($parts[$index].Trim().Trim('"')).Replace('/', '\').TrimEnd('\')
            if ($entry -eq $folder) {
                if ($Action -eq 'add') { return $raw }
                $parts.RemoveAt($index)
            }
        }
        $parts.Insert(0, $folder)
    } elseif ($Action -eq 'remove') {
        if (!$parts.Remove($folder)) { return $raw }
    } else {
        throw 'Unexpected PATH operation.'
    }
    $next = $parts -join ';'
    if ($next.Length -gt 32766) { throw 'User PATH would exceed the Windows limit.' }
    if ($parts.Count) { return $next }
}
function Update-YeUserPath {
    $folder = [IO.Path]::GetFullPath($env:YE_PATH_FOLDER).TrimEnd('\')
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', ($env:YE_PATH_ACTION -ne 'preview'))
    try {
        $raw = $key.GetValue('Path', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
        $kind = if ($null -eq $raw) { [Microsoft.Win32.RegistryValueKind]::ExpandString } else { $key.GetValueKind('Path') }
        if ($kind -notin 'String','ExpandString') { throw 'Unexpected user PATH format.' }
        $next = Get-YeUpdatedPath $raw $folder $env:YE_PATH_ACTION
        if ($raw -ceq $next) { return }
        if ($env:YE_PATH_ACTION -eq 'preview') { Write-Output 'changed'; return }
        if ($raw -cne $key.GetValue('Path', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)) { throw 'User PATH changed. Retry.' }
        if ($null -ne $next) {
            $key.SetValue('Path', $next, $kind)
        } else {
            $key.DeleteValue('Path', $false)
        }
        Write-Output 'changed'
    } finally {
        $key.Dispose()
    }
}
