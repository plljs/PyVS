@echo off
setlocal EnableExtensions EnableDelayedExpansion
chcp 65001 >nul

for %%I in ("%~dp0..") do set "ROOT=%%~fI"
for %%I in ("%ROOT%/poemandroid") do set "ANDROID=%%~fI"
for %%I in ("%ANDROID%/environment/android-sdk/platform-tools/adb.exe") do set "ADB=%%~fI"
set "OUT_DIR=%ANDROID%\app\build\outputs\apk\debug"
set "APK_ARM64=%OUT_DIR%\app-arm64-v8a-debug.apk"
set "APK_UNIVERSAL=%OUT_DIR%\app-universal-debug.apk"
set "APK=%OUT_DIR%\app-debug.apk"
for %%I in ("%ANDROID%/build.bat") do set "BUILD=%%~fI"
set "PKG=jensen.poem"
set "LAUNCH=1"
set "UNINSTALL=0"
set "SERIAL=%ANDROID_SERIAL%"
set "SERIAL_EXPLICIT=0"

:args
if "%~1"=="" goto args_done
if /I "%~1"=="--no-launch" set "LAUNCH=0"
if /I "%~1"=="--uninstall" set "UNINSTALL=1"
if /I "%~1"=="--serial" (
  if "%~2"=="" (
    echo [ERROR] --serial requires a device serial number.
    exit /b 2
  )
  set "SERIAL=%~2"
  set "SERIAL_EXPLICIT=1"
  shift
)
shift
goto args
:args_done

if not exist "%ADB%" (
  echo [ERROR] adb was not found: %ADB%
  exit /b 2
)

echo [1/4] Building debug APK...
pushd "%ANDROID%"
if exist "%OUT_DIR%" del /q "%OUT_DIR%\*.apk" >nul 2>nul
call "%BUILD%" :app:assembleDebug -PsplitDebugAbi -q
set "RC=%ERRORLEVEL%"
popd
if not "%RC%"=="0" (
  echo [ERROR] APK build failed with exit code %RC%.
  exit /b %RC%
)
rem 优先安装 arm64 包,没有则退回 universal 包
if exist "%APK_ARM64%" set "APK=%APK_ARM64%"
if not exist "%APK_ARM64%" if exist "%APK_UNIVERSAL%" set "APK=%APK_UNIVERSAL%"
echo      Exported APKs:
if exist "%APK_ARM64%" for %%F in ("%APK_ARM64%") do echo        arm64-v8a: %%~fF  (%%~zF bytes)
if exist "%APK_UNIVERSAL%" for %%F in ("%APK_UNIVERSAL%") do echo        universal: %%~fF  (%%~zF bytes)
if not exist "%APK%" (
  echo [ERROR] Build completed but APK was not found: %APK%
  exit /b 3
)
for %%F in ("%APK%") do echo      APK: %%~fF  (%%~zF bytes, %%~tF)

echo [2/4] Checking Android devices...
"%ADB%" start-server >nul 2>&1
set "COUNT=0"
set "FIRST="
set "SERIAL_FOUND=0"
set "UNAUTHORIZED=0"
set "OFFLINE=0"
for /f "skip=1 tokens=1,2" %%A in ('"%ADB%" devices') do (
  if "%%B"=="device" (
    set /a COUNT+=1
    if not defined FIRST set "FIRST=%%A"
    if "%%A"=="!SERIAL!" set "SERIAL_FOUND=1"
  )
  if "%%B"=="unauthorized" (
    set /a UNAUTHORIZED+=1
    echo      Unauthorized device: %%A. Unlock the phone and accept the USB debugging prompt.
  )
  if "%%B"=="offline" (
    set /a OFFLINE+=1
    echo      Offline device: %%A. Reconnect the cable or restart adb.
  )
)
if "!COUNT!"=="0" (
  echo [ERROR] No authorized Android device is available to adb.
  if "!UNAUTHORIZED!"=="0" if "!OFFLINE!"=="0" echo         Connect a phone, enable USB debugging, then accept its authorization prompt.
  echo         Current adb devices:
  "%ADB%" devices -l
  exit /b 4
)
if "!SERIAL_EXPLICIT!"=="1" (
  if "!SERIAL_FOUND!"=="0" (
    echo [ERROR] Requested serial is not an authorized online device: !SERIAL!
    "%ADB%" devices -l
    exit /b 5
  )
) else if not defined SERIAL (
  if !COUNT! GTR 1 (
    echo [ERROR] !COUNT! authorized devices are connected. Rerun with --serial DEVICE_SERIAL.
    "%ADB%" devices -l
    exit /b 5
  )
  set "SERIAL=!FIRST!"
) else (
  if "!SERIAL_FOUND!"=="0" (
    echo [ERROR] ANDROID_SERIAL is not an authorized online device: !SERIAL!
    "%ADB%" devices -l
    exit /b 5
  )
)
echo      Device: !SERIAL!

echo [3/4] Installing APK...
if "!UNINSTALL!"=="1" (
  "%ADB%" -s "!SERIAL!" uninstall %PKG% >nul 2>&1
)
set "INSTALL_LOG=%TEMP%\poem-install-!RANDOM!-!RANDOM!.log"
"%ADB%" -s "!SERIAL!" install -r -d "%APK%" >"!INSTALL_LOG!" 2>&1
set "INSTALL_RC=!ERRORLEVEL!"
type "!INSTALL_LOG!"
if not "!INSTALL_RC!"=="0" (
  findstr /I /C:"INSTALL_FAILED_USER_RESTRICTED" "!INSTALL_LOG!" >nul
  if not errorlevel 1 (
    echo [ERROR] The phone denied the install. Unlock it and approve the install prompt, or enable USB app installs in its security settings.
  ) else (
    findstr /I /C:"INSTALL_FAILED_UPDATE_INCOMPATIBLE" "!INSTALL_LOG!" >nul
    if not errorlevel 1 (
      echo [ERROR] The installed app and this APK have different signing certificates.
      echo         Do not use --uninstall unless you accept that uninstalling may erase Poem app data.
    ) else (
      echo [ERROR] APK install failed with exit code !INSTALL_RC!.
    )
  )
  del "!INSTALL_LOG!" >nul 2>&1
  exit /b 6
)
del "!INSTALL_LOG!" >nul 2>&1

if "!LAUNCH!"=="1" (
  echo [4/4] Launching Poem...
  "%ADB%" -s "!SERIAL!" shell monkey -p %PKG% -c android.intent.category.LAUNCHER 1
  if errorlevel 1 (
    echo [ERROR] APK installed, but Poem could not be launched.
    exit /b 7
  )
) else (
  echo [4/4] Launch skipped.
)
echo Done.
endlocal
exit /b 0
