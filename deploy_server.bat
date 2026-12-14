@echo off
setlocal
set "ROOT=%~dp0"
set "SERVER=%ROOT%nest-admin-main"
set "SITE=%ROOT%website"

echo [1/4] Building product website...
pushd "%SITE%"
call npm ci --legacy-peer-deps
if errorlevel 1 exit /b 1
call npm run build
if errorlevel 1 exit /b 1
popd

echo [2/4] Copying website static files into the server bundle...
if not exist "%SERVER%\website" mkdir "%SERVER%\website"
robocopy "%SITE%\out" "%SERVER%\website" /MIR
if errorlevel 8 exit /b 1

echo [3/4] Building Nest server...
pushd "%SERVER%"
call pnpm install --frozen-lockfile
if errorlevel 1 exit /b 1
call pnpm run build
if errorlevel 1 exit /b 1
popd

echo [4/4] Done. Deploy nest-admin-main with WEBSITE_ROOT=./website.
endlocal
