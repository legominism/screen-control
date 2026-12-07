@echo off
net session >nul 2>&1
if not %errorlevel%==0 (
  echo *** 请右键本文件，选择“以管理员身份运行” ***
  pause
  exit /b
)
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0install.ps1"
