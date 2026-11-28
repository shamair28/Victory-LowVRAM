@echo off
title VIctory Low-VRAM Launcher
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0Launch-VIctory.ps1" %*
if errorlevel 1 (
    echo.
    echo Launcher exited with an error. Press any key to close...
    pause >nul
)
