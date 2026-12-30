param(
    [string]$EnvFile = "",
    [int]$Port = 0
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $root

$releaseBin = Join-Path $root 'target\release\discord-mcp.exe'
$debugBin = Join-Path $root 'target\debug\discord-mcp.exe'
$bin = if (Test-Path $releaseBin) { $releaseBin } elseif (Test-Path $debugBin) { $debugBin } else {
    throw "Binaire introuvable. Lancez d'abord : cargo build --release"
}

$env:DISCORD_MCP_HOME = $root
if ($Port -gt 0) {
    $env:FASTMCP_PORT = "$Port"
}

$argsList = @()
if ($EnvFile) {
    $argsList += @('--env-file', $EnvFile)
} elseif (-not (Test-Path (Join-Path $root '.env'))) {
    $nodeEnv = 'C:\Users\Deamon\Desktop\Backup\Serveur MCP\serveur_discord\.env'
    if (Test-Path $nodeEnv) {
        $argsList += @('--env-file', $nodeEnv)
    }
}

& $bin @argsList
