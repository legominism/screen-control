# ScreenControl 安装脚本
# 用法：右键“以管理员身份运行 PowerShell”，执行：
#   powershell -ExecutionPolicy Bypass -File install.ps1
$ErrorActionPreference = "Stop"

$taskName = "ScreenControl"
$installDir = Join-Path $env:LOCALAPPDATA "Programs\ScreenControl"
$exeSrc = Join-Path $PSScriptRoot "ScreenControl.exe"

if (-not (Test-Path $exeSrc)) { throw "未找到 ScreenControl.exe，请把安装包解压后运行本脚本" }

Write-Host "[1/4] 创建安装目录: $installDir"
New-Item -ItemType Directory -Force $installDir | Out-Null
Copy-Item $exeSrc (Join-Path $installDir "ScreenControl.exe") -Force

Write-Host "[2/4] 创建开始菜单快捷方式"
$startMenu = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs"
$ws = New-Object -ComObject WScript.Shell
$lnk = $ws.CreateShortcut((Join-Path $startMenu "ScreenControl.lnk"))
$lnk.TargetPath = Join-Path $installDir "ScreenControl.exe"
$lnk.WorkingDirectory = $installDir
$lnk.Description = "ScreenControl 屏幕控制"
$lnk.Save()

Write-Host "[3/4] 注册开机自启（最高权限，登录触发，不弹 UAC）"
schtasks /Create /TN $taskName /TR "`"$(Join-Path $installDir 'ScreenControl.exe')`"" /SC ONLOGON /RL HIGHEST /F | Out-Null

Write-Host "[4/4] 启动"
Start-Process (Join-Path $installDir "ScreenControl.exe")

Write-Host ""
Write-Host "安装完成。程序已启动，托盘可见。"
Write-Host "卸载请运行 uninstall.ps1（同目录）。"
Read-Host "按回车退出"
