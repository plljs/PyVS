@echo off
setlocal
cd /d "%~dp0"

echo [PoemAI] Starting CLI debug mode...
echo [PoemAI] Workspace: %CD%

if "%~1"=="" (
  cargo run -p poem-cli -- --tui
) else (
  cargo run -p poem-cli -- %*
)
exit /b %ERRORLEVEL%
