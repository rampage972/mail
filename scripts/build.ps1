param([switch]$DebugBuild)
$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
$cargoPath = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
if (-not (Test-Path -LiteralPath $cargoPath)) {
    $cargoCommand = Get-Command cargo -ErrorAction SilentlyContinue
    if (-not $cargoCommand) { throw 'Cargo was not found. Install Rust stable MSVC, then reopen PowerShell.' }
    $cargoPath = $cargoCommand.Source
}
Push-Location -LiteralPath $projectRoot
try {
    $metadataJson = & $cargoPath metadata --locked --no-deps --format-version 1
    if ($LASTEXITCODE -ne 0) { throw 'Cargo could not read the project. See the error above.' }
    $metadata = ($metadataJson -join "`n") | ConvertFrom-Json
    $profile = if ($DebugBuild) { 'debug' } else { 'release' }
    $sourceBinary = Join-Path $metadata.target_directory "$profile\rgmail.exe"
    $running = Get-Process -Name rgmail -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $sourceBinary }
    if ($running) { throw "RgMail is using $sourceBinary. Exit it from the tray menu, then build again." }
    $buildArguments = @('build', '--locked', '--bin', 'rgmail')
    if (-not $DebugBuild) { $buildArguments += '--release' }
    Write-Host "Building RgMail ($profile) in $projectRoot"
    & $cargoPath @buildArguments | Out-Host
    if ($LASTEXITCODE -ne 0) { throw 'RgMail build failed. See the compiler error above; no binary was packaged.' }
    if (-not (Test-Path -LiteralPath $sourceBinary)) { throw "Build completed but the executable was not found: $sourceBinary" }
    if (-not $DebugBuild) {
        $packageDir = Join-Path $projectRoot 'dist\RgMail'
        $packageBinary = Join-Path $packageDir 'rgmail.exe'
        $packageRunning = Get-Process -Name rgmail -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $packageBinary }
        if ($packageRunning) { throw 'Build succeeded. Exit RgMail from dist\RgMail before packaging, then run build.ps1 again.' }
        New-Item -ItemType Directory -Path $packageDir -Force | Out-Null
        Copy-Item -LiteralPath $sourceBinary -Destination $packageBinary -Force
        Write-Host "Packaged: $packageBinary"
    }
    # The only success-stream output is the executable path, for run/install callers.
    Write-Output $sourceBinary
} finally { Pop-Location }
