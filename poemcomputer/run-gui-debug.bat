@echo off
setlocal
cd /d "%~dp0"

echo [PoemAI] Starting GUI debug mode...
echo [PoemAI] Workspace: %CD%

if not exist "crates\poem-gui\ui\node_modules" (
  echo [PoemAI] Frontend dependencies not found. Running npm install...
  pushd "crates\poem-gui\ui" || exit /b 1
  call npm install || exit /b 1
  popd
)

pushd "crates\poem-gui" || exit /b 1
call ".\ui\node_modules\.bin\tauri.cmd" dev
set "EXIT_CODE=%ERRORLEVEL%"
popd

exit /b %EXIT_CODE%
