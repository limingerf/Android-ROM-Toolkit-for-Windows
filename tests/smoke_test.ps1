$ErrorActionPreference = "Stop"
$RootDir = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
$RustDir = Join-Path $RootDir "rust"
$DotnetSln = Join-Path $RootDir "dotnet\Art.Next.sln"

Write-Host "=== [1/5] Running Rust unit tests ===" -ForegroundColor Cyan
Push-Location $RustDir
try {
    & cargo test --workspace
    if ($LASTEXITCODE -ne 0) { throw "cargo test failed" }

    Write-Host "=== [2/5] Building Rust workspace (Release) + csbindgen ===" -ForegroundColor Cyan
    & cargo build --workspace --release
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
}
finally { Pop-Location }

$Cli = Join-Path $RustDir "target\release\art-cli.exe"
$Mcp = Join-Path $RustDir "target\release\art-mcp.exe"

Write-Host "=== [3/5] Running CLI end-to-end smoke test ===" -ForegroundColor Cyan
$TmpProj = Join-Path $env:TEMP "DNA_ArtSmokeTest"
if (Test-Path $TmpProj) { Remove-Item $TmpProj -Recurse -Force }

& $Cli init $TmpProj
$PartDir = Join-Path $TmpProj "WORKSPACE\vendor\etc"
New-Item -ItemType Directory -Path $PartDir -Force | Out-Null
Set-Content -Path (Join-Path $PartDir "sample.prop") -Value "ro.test=1"
& $Cli autofill-meta $TmpProj vendor

$RawIn = Join-Path $TmpProj "INPUT\test.img"
$SparseMid = Join-Path $TmpProj "OUT\test.simg"
$RawOut = Join-Path $TmpProj "OUT\test_roundtrip.img"
$bytes = New-Object byte[] 16384
$bytes[0] = 0x41; $bytes[1] = 0x52; $bytes[2] = 0x54; $bytes[12288] = 0x7F
[System.IO.File]::WriteAllBytes($RawIn, $bytes)

& $Cli img2simg $RawIn $SparseMid
$det = (& $Cli detect $SparseMid).Trim()
if ($det -ne "SPARSE") { throw "Expected SPARSE, got $det" }

& $Cli simg2img $SparseMid $RawOut
$h1 = (Get-FileHash $RawIn -Algorithm SHA256).Hash
$h2 = (Get-FileHash $RawOut -Algorithm SHA256).Hash
if ($h1 -ne $h2) { throw "Sparse roundtrip hash mismatch!" }
Write-Host "CLI Sparse roundtrip SHA256 verified: $h1" -ForegroundColor Green

Write-Host "=== [4/5] Testing MCP stdio JSON-RPC ===" -ForegroundColor Cyan
$mcpInput = '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}' + "`n" + '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}'
$mcpOut = ($mcpInput | & $Mcp) -join "`n"
if ($mcpOut -notmatch "art-mcp-rust" -or $mcpOut -notmatch "autofill_metadata") {
    throw "MCP output validation failed: $mcpOut"
}
Write-Host "MCP stdio verified." -ForegroundColor Green

Write-Host "=== [5/5] Building .NET 8 WPF-UI solution ===" -ForegroundColor Cyan
& dotnet build $DotnetSln -c Release
if ($LASTEXITCODE -ne 0) { throw "dotnet build failed" }

Remove-Item $TmpProj -Recurse -Force
Write-Host "ALL SMOKE TESTS PASSED!" -ForegroundColor Green
