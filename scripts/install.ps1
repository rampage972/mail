param([switch]$EnableStartup, [switch]$UseBuiltBinary)
$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
Push-Location -LiteralPath $projectRoot
try {
    if (Get-Process -Name rgmail,lightmail -ErrorAction SilentlyContinue) { throw 'Exit RgMail/LightMail before installing or updating.' }
    if ($UseBuiltBinary) {
        $sourceBinary = Join-Path $projectRoot 'dist\RgMail\rgmail.exe'
        if (-not (Test-Path -LiteralPath $sourceBinary)) { throw 'No prebuilt binary found in dist\RgMail.' }
    } else {
        $sourceBinary = & (Join-Path $PSScriptRoot 'build.ps1')
    }
    $installDir = Join-Path $env:LOCALAPPDATA 'Programs\RgMail'
    New-Item -ItemType Directory -Path $installDir -Force | Out-Null
    $executablePath = Join-Path $installDir 'rgmail.exe'
    $startupWasEnabled = (Test-Path -LiteralPath (Join-Path ([Environment]::GetFolderPath('Startup')) 'RgMail.lnk')) -or (Test-Path -LiteralPath (Join-Path ([Environment]::GetFolderPath('Startup')) 'LightMail.lnk'))
    Copy-Item -LiteralPath $sourceBinary -Destination $executablePath
    $shortcutProcess = Start-Process -FilePath $executablePath -ArgumentList '--install-shortcut' -WindowStyle Hidden -Wait -PassThru
    if ($shortcutProcess.ExitCode -ne 0) { throw 'Could not create the Start Menu shortcut.' }
    if ($EnableStartup -or $startupWasEnabled) {
        $startupProcess = Start-Process -FilePath $executablePath -ArgumentList '--enable-startup' -WindowStyle Hidden -Wait -PassThru
        if ($startupProcess.ExitCode -ne 0) { throw 'Could not enable startup.' }
    }
    Write-Host "Installed: $executablePath"
    Write-Host 'Open RgMail from Start Menu, then select Pin to taskbar.'
} finally { Pop-Location }
