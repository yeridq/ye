param(
    [string]$Binary = (Join-Path $HOME '.cargo\bin\ye.exe'),
    [switch]$Uninstall
)
$ErrorActionPreference = 'Stop'
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$name = "Ye Replay Cleanup - $($identity.User.Value)"
$description = 'Delete only Ye replay files older than 24 hours for the signed-in user.'
$current = Get-ScheduledTask -TaskName $name -TaskPath '\' -ErrorAction SilentlyContinue
if ($current -and $current.Description -ne $description) { throw 'Task name is already in use.' }
if ($Uninstall) {
    if ($current) { Unregister-ScheduledTask -InputObject $current -Confirm:$false }
    return
}
$file = Get-Item -LiteralPath $Binary
if ($file.Name -ne 'ye.exe' -or $file.PSIsContainer -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
    throw 'Expected the installed Ye executable.'
}
$action = New-ScheduledTaskAction -Execute $file.FullName -Argument '--no-store cleanup' -WorkingDirectory $file.DirectoryName
$repeat = New-ScheduledTaskTrigger -Once -At (Get-Date).AddMinutes(5) -RepetitionInterval (New-TimeSpan -Minutes 5)
$login = New-ScheduledTaskTrigger -AtLogOn -User $identity.Name
$principal = New-ScheduledTaskPrincipal -UserId $identity.Name -LogonType Interactive -RunLevel Limited
$settings = New-ScheduledTaskSettingsSet -StartWhenAvailable -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit (New-TimeSpan -Minutes 2) -MultipleInstances IgnoreNew
$task = Register-ScheduledTask -TaskName $name -TaskPath '\' -Action $action -Description $description -Trigger @($repeat, $login) -Principal $principal -Settings $settings -Force
$task | Select-Object TaskName, State, Description
