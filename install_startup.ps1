param(
    [string]$TaskName = 'DiscordMcpRust',
    [string]$EnvFile = '',
    [switch]$Uninstall
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $MyInvocation.MyCommand.Path

if ($Uninstall) {
    Unregister-ScheduledTask -TaskName $TaskName -Confirm:$false -ErrorAction SilentlyContinue
    Write-Output "Tâche '$TaskName' supprimée."
    exit 0
}

$startScript = Join-Path $root 'start_server.ps1'
$scriptArgs = "-NoProfile -WindowStyle Hidden -ExecutionPolicy Bypass -File `"$startScript`""
if ($EnvFile) {
    $scriptArgs += " -EnvFile `"$EnvFile`""
}

$action = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument $scriptArgs -WorkingDirectory $root
$trigger = New-ScheduledTaskTrigger -AtLogOn -User $env:USERNAME
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1)

Register-ScheduledTask -TaskName $TaskName -Action $action -Trigger $trigger -Settings $settings -Description 'Serveur MCP Discord (Rust / litemcp)' -Force | Out-Null
Write-Output "Tâche de démarrage '$TaskName' installée (démarrage automatique à l'ouverture de session)."
