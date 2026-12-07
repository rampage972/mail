$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
Push-Location -LiteralPath $projectRoot
try {
    $executablePath = & (Join-Path $PSScriptRoot 'build.ps1')
    Start-Process -FilePath $executablePath -WorkingDirectory $projectRoot
} finally { Pop-Location }
