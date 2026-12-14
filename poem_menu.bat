@echo off
setlocal EnableExtensions
set "ROOT=%~dp0"
if "%ROOT:~-1%"=="\" set "ROOT=%ROOT:~0,-1%"
title Poem 构建部署菜单

:menu
cls
echo ==============================================
echo                Poem 构建部署菜单
echo ==============================================
echo.
echo   [1] 调试 Windows exe（构建前端 + cargo run）
echo   [2] 导出 Windows dist 安装包
echo   [3] 打包全部前后端，完整构建并上传到服务器
echo   [4] 重启服务器 Docker
echo   [5] 编译 debug APK 并安装到手机
echo   [6] 编译 release APK（poem-keys 签名）并安装到手机
echo   [7] 一键编译 dist 并打包安装程序 PoemAI-Setup.exe
echo   [8] 设置版本号（Android / Windows / 安装程序）
echo   [9] 查看当前版本号
echo   [A] 复制 poemcomputer\dist 到 poemdist 并打包（不重新编译）
echo   [B] 直接打包 PoemAI-Setup.exe（不编译、不复制）
echo   [C] 查看 APK 输出位置（debug / release）
echo   [D] 签名插件 .pvix（开发密钥）
echo   [P] 签名插件 .pvix（正式密钥，请在离线机器使用）
echo   [0] 退出
echo.
echo ==============================================
set "CHOICE="
set /p "CHOICE=请输入选项 [0-9/A/B/C/D/P]: "

if "%CHOICE%"=="1" goto debug_exe
if "%CHOICE%"=="2" goto export_dist
if "%CHOICE%"=="3" goto deploy_all
if "%CHOICE%"=="4" goto restart_docker
if "%CHOICE%"=="5" goto debug_apk
if "%CHOICE%"=="6" goto release_apk
if "%CHOICE%"=="7" goto build_installer
if "%CHOICE%"=="8" goto set_version
if "%CHOICE%"=="9" goto show_version
if /i "%CHOICE%"=="A" goto copy_and_pack
if /i "%CHOICE%"=="B" goto pack_only
if /i "%CHOICE%"=="C" goto show_apk
if /i "%CHOICE%"=="D" goto sign_dev
if /i "%CHOICE%"=="P" goto sign_prod
if "%CHOICE%"=="0" goto end
echo 无效选项，请重新输入。
pause
goto menu

:debug_exe
echo.
echo ^>^>^> 调试 Windows exe ...
powershell.exe -NoProfile -ExecutionPolicy RemoteSigned -Command "Set-Location 'D:\poem\poemcomputer\crates\poem-gui\ui'; npm run build; if ($?) { Set-Location 'D:\poem\poemcomputer'; cargo run -p poem-gui --bin poem-gui-app }"
goto done

:export_dist
echo.
echo ^>^>^> 导出 Windows dist ...
pushd "%ROOT%\poemcomputer"
powershell.exe -NoProfile -ExecutionPolicy RemoteSigned -File ".\scripts\package-all.ps1" -IncludeLocalServices -DownloadLocalServices -LocalServicesDirectory ".\.memos-services\windows"
popd
goto done

:deploy_all
echo.
echo ^>^>^> 构建官网 + 后台前端 + Nest 后端并上传服务器（会提示输入 SSH 密码）...
python "%ROOT%\scripts\deploy_server.py"
goto done

:restart_docker
echo.
echo ^>^>^> 重启服务器 Docker（会提示输入 SSH 密码）...
python "%ROOT%\scripts\restart_docker.py"
goto done

:debug_apk
echo.
echo ^>^>^> 编译并安装 debug APK ...
call "%ROOT%\scripts\build_install_apk.bat"
goto done

:release_apk
echo.
echo ^>^>^> 编译并安装 release APK ...
powershell.exe -NoProfile -ExecutionPolicy RemoteSigned -Command ". 'D:\poem\poem-keys\set-signing-env.ps1'; & '%ROOT%\scripts\build_release_install.bat'; exit $LASTEXITCODE"
goto done

:build_installer
echo.
echo ^>^>^> [1/3] 编译 poemcomputer dist ...
pushd "%ROOT%\poemcomputer"
powershell.exe -NoProfile -ExecutionPolicy RemoteSigned -File ".\scripts\package-all.ps1" -IncludeLocalServices -DownloadLocalServices -LocalServicesDirectory ".\.memos-services\windows"
set "RC=%ERRORLEVEL%"
popd
if not "%RC%"=="0" (
  echo [错误] dist 编译失败，退出码 %RC%
  goto done
)
goto copy_step

:copy_and_pack
echo.
echo ^>^>^> 跳过编译，直接使用现有 poemcomputer\dist
goto copy_step

:copy_step
if not exist "%ROOT%\poemcomputer\dist\PoemAI.exe" (
  echo [错误] 未找到 poemcomputer\dist\PoemAI.exe，请先编译 dist（菜单 7）
  goto done
)
echo.
echo ^>^>^> [2/3] 复制 dist 到 poemPCinstall\poemdist ...
robocopy "%ROOT%\poemcomputer\dist" "%ROOT%\poemPCinstall\poemdist" /MIR /NFL /NDL /NJH /NJS /NP
if %ERRORLEVEL% GEQ 8 (
  echo [错误] 复制失败，robocopy 退出码 %ERRORLEVEL%
  goto done
)
goto pack_step

:pack_only
echo.
echo ^>^>^> 跳过编译和复制，直接使用现有 poemPCinstall\poemdist
goto pack_step

:pack_step
if exist "%ROOT%\poemPCinstall\poemdist\poem-cli.exe" (
  if not exist "%ROOT%\poemPCinstall\poemdist\poemcli.exe" move /Y "%ROOT%\poemPCinstall\poemdist\poem-cli.exe" "%ROOT%\poemPCinstall\poemdist\poemcli.exe" >nul
)
if not exist "%ROOT%\poemPCinstall\poemdist\PoemAI.exe" (
  echo [错误] poemdist 中缺少 PoemAI.exe
  goto done
)
if not exist "%ROOT%\poemPCinstall\poemdist\poemcli.exe" (
  echo [错误] poemdist 中缺少 poemcli.exe
  goto done
)

echo.
echo ^>^>^> [3/3] 打包 PoemAI-Setup.exe ...
call :ensure_rc
if errorlevel 1 goto done
pushd "%ROOT%\poemPCinstall"
if not exist node_modules (
  call pnpm install
  if errorlevel 1 (
    popd
    echo [错误] 安装依赖失败
    goto done
  )
)
call node scripts\build-installer.cjs
set "RC=%ERRORLEVEL%"
popd
if not "%RC%"=="0" (
  echo [错误] 安装程序打包失败，退出码 %RC%
  goto done
)
echo.
echo 完成: %ROOT%\poemPCinstall\dist-installer\PoemAI-Setup.exe
goto done

:set_version
echo.
echo 当前版本号:
powershell.exe -NoProfile -ExecutionPolicy RemoteSigned -File "%ROOT%\scripts\set_version.ps1" -Target show
echo.
echo   [1] Android 版本号（versionName，versionCode 自动 +1，可自定义）
echo   [2] Windows PoemAI 版本号
echo   [3] PoemAI-Setup.exe 安装程序版本号
echo   [0] 返回
set "VCHOICE="
set /p "VCHOICE=请输入选择 [0-3]: "
if "%VCHOICE%"=="0" goto menu
set "VTARGET="
if "%VCHOICE%"=="1" set "VTARGET=android"
if "%VCHOICE%"=="2" set "VTARGET=windows"
if "%VCHOICE%"=="3" set "VTARGET=installer"
if not defined VTARGET (
  echo 无效选择。
  pause
  goto set_version
)
set "VVER="
set /p "VVER=请输入新版本号（如 1.2.3，留空取消）: "
if not defined VVER goto set_version
set "VCODE=0"
if "%VTARGET%"=="android" (
  set /p "VCODE=请输入 versionCode（留空=自动 +1）: "
)
if not defined VCODE set "VCODE=0"
powershell.exe -NoProfile -ExecutionPolicy RemoteSigned -File "%ROOT%\scripts\set_version.ps1" -Target %VTARGET% -Version "%VVER%" -VersionCode %VCODE%
echo.
pause
goto set_version

:show_version
echo.
echo 当前版本号:
powershell.exe -NoProfile -ExecutionPolicy RemoteSigned -File "%ROOT%\scripts\set_version.ps1" -Target show
goto done

:ensure_rc
where rc.exe >nul 2>nul
if not errorlevel 1 exit /b 0
set "SDKBIN="
set "SDKROOT=%ProgramFiles(x86)%\Windows Kits\10\bin"
for /f "delims=" %%D in ('dir /b /ad /o-n "%SDKROOT%\10.*" 2^>nul') do call :try_sdk "%%D"
if not defined SDKBIN echo [错误] 未找到 rc.exe，请安装 Windows 10/11 SDK
if not defined SDKBIN exit /b 1
set "PATH=%SDKBIN%;%PATH%"
echo 已找到 Windows SDK rc.exe: %SDKBIN%
exit /b 0

:try_sdk
if defined SDKBIN exit /b 0
if exist "%SDKROOT%\%~1\x64\rc.exe" set "SDKBIN=%SDKROOT%\%~1\x64"
exit /b 0

:show_apk
echo.
set "APK_OUT=%ROOT%\poemandroid\app\build\outputs\apk"
call :list_apk debug "%APK_OUT%\debug"
call :list_apk release "%APK_OUT%\release"
echo.
set "OPENDIR="
set /p "OPENDIR=打开目录？ [D=debug  R=release  回车=不打开]: "
if /i "%OPENDIR%"=="D" if exist "%APK_OUT%\debug" start "" explorer "%APK_OUT%\debug"
if /i "%OPENDIR%"=="R" if exist "%APK_OUT%\release" start "" explorer "%APK_OUT%\release"
goto done

:list_apk
echo [%~1] 目录: %~2
if not exist "%~2" (
  echo     （目录不存在，尚未编译）
  echo.
  exit /b 0
)
set "FOUND="
for %%F in ("%~2\*.apk") do (
  set "FOUND=1"
  echo     %%~nxF  [%%~zF 字节, %%~tF]
)
if not defined FOUND echo     （目录中没有 APK）
echo.
exit /b 0

:sign_dev
set "KEYNAME=开发密钥"
set "KEYFILE=%ROOT%\poem-keys\market-dev.key"
goto sign_plugin

:sign_prod
set "KEYNAME=正式密钥"
set "KEYFILE=%ROOT%\poem-keys\market-prod.key"
echo.
echo [提醒] 正式密钥私钥应只保存在离线机器上，并做好备份。
goto sign_plugin

:sign_plugin
echo.
echo ^>^>^> 插件签名 - %KEYNAME%
echo     私钥文件: %KEYFILE%
set "SIGN_JS=%ROOT%\server\nest-admin-main\scripts\market-sign.mjs"
where node >nul 2>nul
if errorlevel 1 (
  echo [错误] 未找到 node，请先安装 Node.js
  goto done
)
if not exist "%SIGN_JS%" (
  echo [错误] 未找到签名工具: %SIGN_JS%
  goto done
)
if not exist "%ROOT%\poem-keys" mkdir "%ROOT%\poem-keys"
if exist "%KEYFILE%" goto sign_have_key
echo.
echo 尚未生成%KEYNAME%。
set "GEN="
set /p "GEN=现在生成吗？生成后请立即备份私钥 [Y/N]: "
if /i not "%GEN%"=="Y" goto done
node "%SIGN_JS%" keygen "%KEYFILE%"
if errorlevel 1 goto done
echo.
echo 请把上面的公钥(hex)登记到后台「密钥」页面，再继续签名。
:sign_have_key
echo.
node "%SIGN_JS%" info "%KEYFILE%"
echo.
set "PVIX="
set /p "PVIX=请输入插件 .pvix 路径（可直接拖入文件，留空返回）: "
if not defined PVIX goto menu
set "PVIX=%PVIX:"=%"
if not exist "%PVIX%" (
  echo [错误] 找不到文件: %PVIX%
  goto done
)
echo.
echo 正在签名: %PVIX%
node "%SIGN_JS%" sign "%KEYFILE%" "%PVIX%" --json > "%PVIX%.sig.json"
if errorlevel 1 (
  del /q "%PVIX%.sig.json" >nul 2>nul
  echo [错误] 签名失败
  goto done
)
type "%PVIX%.sig.json"
echo.
echo 签名结果已保存: %PVIX%.sig.json
echo 提醒: 签名后不要再修改 .pvix 的任何字节，否则需要重新签名。
goto done

:done
chcp 936 >nul
echo.
echo ==============================================
echo 执行结束。
pause
goto menu

:end
endlocal
exit /b 0
