Set-Location 'D:\poem\poemcomputer'
$log = 'D:\poem\package_gui_final2.log'
Remove-Item $log -ErrorAction SilentlyContinue
& powershell.exe -NoProfile -ExecutionPolicy Bypass -File 'scripts\package-gui.ps1' -SkipPython 2>&1 | ForEach-Object { $_.ToString() | Add-Content -Path $log -Encoding UTF8 }
"EXIT=$LASTEXITCODE" | Add-Content -Path $log -Encoding UTF8
