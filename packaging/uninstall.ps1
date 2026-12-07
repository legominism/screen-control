# ScreenControl 卸载脚本（以管理员身份运行）
$ErrorActionPreference = "SilentlyContinue"
$taskName = "ScreenControl"
$installDir = Join-Path $env:LOCALAPPDATA "Programs\ScreenControl"

Write-Host "[1/4] 结束进程"
Get-Process ScreenControl -ErrorAction SilentlyContinue | Stop-Process -Force

Write-Host "[2/4] 删除开机自启任务"
schtasks /Delete /TN $taskName /F | Out-Null

Write-Host "[3/4] 删除快捷方式"
$startMenu = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs"
Remove-Item (Join-Path $startMenu "ScreenControl.lnk") -Force -ErrorAction SilentlyContinue
$desktop = [Environment]::GetFolderPath("Desktop")
Remove-Item (Join-Path $desktop "ScreenControl.lnk") -Force -ErrorAction SilentlyContinue

Write-Host "[4/4] 删除程序文件（保留配置：$env:APPDATA\ScreenControl）"
Remove-Item $installDir -Recurse -Force -ErrorAction SilentlyContinue

Write-Host "卸载完成。如需清除配置，请手动删除 $env:APPDATA\ScreenControl"
Read-Host "按回车退出"
