param(
    [string]$Configuration = "Release",
    [string]$Runtime = "win-x64",
    [switch]$SelfContained = $true
)

$ErrorActionPreference = "Stop"
$RootDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$RustDir = Join-Path $RootDir "rust"
$DotnetDir = Join-Path $RootDir "dotnet"
$DistDir = Join-Path $RootDir "dist\A.R.T-Next-Windows-amd64"
$ZipPath = Join-Path $RootDir "dist\A.R.T-Next-Windows-amd64.zip"

Write-Host "[1/4] Building Rust workspace ($Configuration)..." -ForegroundColor Cyan
Push-Location $RustDir
try {
    $cargoArgs = @("build", "--workspace")
    if ($Configuration -eq "Release") { $cargoArgs += "--release" }
    & cargo @cargoArgs
    if ($LASTEXITCODE -ne 0) { throw "Cargo build failed." }
}
finally { Pop-Location }

$rustProfile = if ($Configuration -eq "Release") { "release" } else { "debug" }
$rustOutDir = Join-Path $RustDir "target\$rustProfile"

Write-Host "[2/4] Publishing WPF-UI desktop app..." -ForegroundColor Cyan
if (Test-Path $DistDir) { Remove-Item $DistDir -Recurse -Force }
New-Item -ItemType Directory -Path $DistDir -Force | Out-Null

$scFlag = if ($SelfContained) { "true" } else { "false" }
& dotnet publish (Join-Path $DotnetDir "Art.Desktop.Wpf\Art.Desktop.Wpf.csproj") `
    -c $Configuration -r $Runtime --self-contained $scFlag -o $DistDir
if ($LASTEXITCODE -ne 0) { throw "dotnet publish failed." }

Write-Host "[3/4] Copying Rust binaries..." -ForegroundColor Cyan
foreach ($bin in @("art_core.dll", "art-cli.exe", "art-mcp.exe")) {
    $src = Join-Path $rustOutDir $bin
    if (Test-Path $src) { Copy-Item $src (Join-Path $DistDir $bin) -Force }
}

$artResSrc = Join-Path $RootDir "art-res"
if (Test-Path $artResSrc) {
    Copy-Item $artResSrc (Join-Path $DistDir "art-res") -Recurse -Force
} else {
    New-Item -ItemType Directory -Path (Join-Path $DistDir "art-res\bin-win-amd64\e2fsprogs") -Force | Out-Null
}

Write-Host "[4/4] Packaging portable ZIP..." -ForegroundColor Cyan
if (Test-Path $ZipPath) { Remove-Item $ZipPath -Force }
Compress-Archive -Path "$DistDir\*" -DestinationPath $ZipPath -CompressionLevel Optimal
Write-Host "Build complete: $ZipPath" -ForegroundColor Green
