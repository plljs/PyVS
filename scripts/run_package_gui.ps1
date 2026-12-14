$ErrorActionPreference = 'Stop'
Set-Location 'D:\poem\poemcomputer'
& powershell.exe -NoProfile -ExecutionPolicy Bypass -File 'scripts\package-gui.ps1' -SkipPython *> 'D:\poem\package_gui_final.log'
"EXIT=$LASTEXITCODE" | Add-Content 'D:\poem\package_gui_final.log'
