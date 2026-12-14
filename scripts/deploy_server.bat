@echo off
chcp 65001 >nul
python "%~dp0deploy_server.py" %*
exit /b %ERRORLEVEL%
