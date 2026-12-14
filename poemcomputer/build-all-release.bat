@echo off
setlocal
cd /d "%~dp0"

echo [PoemAI] Building CLI + GUI + resources (optional SDK: -IncludeSdk)...
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\package-all.ps1" %*
exit /b %ERRORLEVEL%
