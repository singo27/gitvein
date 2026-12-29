$ErrorActionPreference = "Stop"

$RootDir = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Set-Location $RootDir

$CargoToml = Get-Content (Join-Path $RootDir "Cargo.toml") -Raw
$Match = [regex]::Match($CargoToml, '(?ms)^\[workspace\.package\].*?^version\s*=\s*"([^"]+)"')
if (-not $Match.Success) {
    throw "Failed to detect version from Cargo.toml"
}
$Version = $Match.Groups[1].Value

Write-Host "[package-windows] Building release binary..."
cargo build --release --locked -p gitvein-app
if ($LASTEXITCODE -ne 0) {
    throw "cargo build failed with exit code $LASTEXITCODE"
}

$OutDir = Join-Path $RootDir "target\release"
$StageDir = Join-Path $OutDir "bundle\windows-zip\GitVein-$Version-windows-x86_64"
$ZipOut = Join-Path $OutDir "GitVein-$Version-windows-x86_64.zip"

if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
if (Test-Path $ZipOut) { Remove-Item -Force $ZipOut }
New-Item -ItemType Directory -Force -Path $StageDir | Out-Null

Copy-Item (Join-Path $OutDir "gitvein.exe") $StageDir
Copy-Item (Join-Path $RootDir "assets\icon\GitVein.ico") (Join-Path $StageDir "GitVein.ico")
Copy-Item (Join-Path $RootDir "LICENSE") $StageDir
Copy-Item (Join-Path $RootDir "NOTICE") $StageDir
Copy-Item (Join-Path $RootDir "README.md") $StageDir

Compress-Archive -Path "$StageDir\*" -DestinationPath $ZipOut -CompressionLevel Optimal
Write-Host "[package-windows] Created portable archive: $ZipOut"
