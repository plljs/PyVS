@echo off
setlocal EnableExtensions
rem Poem build: the JDK, Android SDK and Gradle cache live in .\environment, inside this project
set "ROOT=%~dp0"
set "ENV_ROOT=%ROOT%environment"
set "JAVA_HOME=%ENV_ROOT%\jdk-17"
set "ANDROID_HOME=%ENV_ROOT%\android-sdk"
set "ANDROID_SDK_ROOT=%ANDROID_HOME%"
set "GRADLE_USER_HOME=%ENV_ROOT%\gradle-cache"
if not exist "%JAVA_HOME%\bin\java.exe" ( echo Missing JDK at %JAVA_HOME% & exit /b 2 )
pushd "%ROOT%"
call "%ROOT%gradlew.bat" %*
set "RESULT=%ERRORLEVEL%"
popd
exit /b %RESULT%
