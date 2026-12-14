@echo off
setlocal
cd /d "%~dp0"

set "DIST_DIR=%CD%\dist\cli"
set "CLI_EXE=%CD%\target\release\poem-cli.exe"

echo [PoemAI] Building CLI release...
echo [PoemAI] Workspace: %CD%
echo [PoemAI] Dist: %DIST_DIR%

echo [PoemAI] Cleaning CLI dist directory...
if exist "%DIST_DIR%" rmdir /s /q "%DIST_DIR%" || exit /b 1
mkdir "%DIST_DIR%" || exit /b 1

cargo build -p poem-cli --release || exit /b 1
cargo build -p poem-Android --features cli --release --bin poem-android || exit /b 1

echo [PoemAI] Exporting CLI executable...
if exist "%CLI_EXE%" (
  copy /y "%CLI_EXE%" "%DIST_DIR%\" >nul || exit /b 1
) else (
  echo [PoemAI] ERROR: CLI exe not found: %CLI_EXE%
  exit /b 1
)

set "ANDROID_EXE=%CD%\target\release\poem-android.exe"
if exist "%ANDROID_EXE%" (
  copy /y "%ANDROID_EXE%" "%DIST_DIR%\" >nul || exit /b 1
) else (
  echo [PoemAI] ERROR: poem-android exe not found: %ANDROID_EXE%
  exit /b 1
)

echo [PoemAI] Copying shared runtime data (prompt catalog, tokenizer vocab, word lists)...
xcopy /e /i /y /q "%CD%\crates\poem-gui\resources\data" "%DIST_DIR%\resources\data" >nul || exit /b 1

echo [PoemAI] CLI release exported to:
echo %DIST_DIR%
exit /b 0
