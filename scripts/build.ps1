# 构建 ScreenControl 单文件版
# 用法: powershell -ExecutionPolicy Bypass -File scripts/build.ps1
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

Write-Host "[1/4] cargo build --release ..."
cargo build --release -p screen-control-win32
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

Write-Host "[2/4] 定位 mt.exe ..."
$mt = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin" -Recurse -Filter mt.exe -ErrorAction SilentlyContinue |
    Where-Object { $_.FullName -match '\\x64\\mt\.exe$' } |
    Sort-Object FullName -Descending | Select-Object -First 1
if (-not $mt) { throw "未找到 mt.exe，请安装 Windows SDK" }

Write-Host "[3/4] 复制并嵌入提权 + DPI 清单 ..."
New-Item -ItemType Directory -Force "$root\dist" | Out-Null
$out = "$root\dist\ScreenControl.exe"
Copy-Item "$root\target\release\screen-control-win32.exe" $out -Force
Start-Sleep -Seconds 1
& $mt.FullName -nologo -manifest "$root\crates\win32-app\app.manifest" "-outputresource:$out;1"
if ($LASTEXITCODE -ne 0) { throw "mt.exe 嵌入清单失败" }

Write-Host "[4/4] 完成"
Get-Item $out | Select-Object FullName, Length
