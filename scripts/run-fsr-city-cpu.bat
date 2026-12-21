@echo off
setlocal EnableExtensions DisableDelayedExpansion
rem Optional 8C/16T profile. Keep the 24 FPS limit, streaming policy and
rem one-way display path of run-fsr-city.bat. No changes to saved settings.
if not exist "%~dp0run-fsr-city.bat" (
    echo ERROR: Place this file beside run-fsr-city.bat and run-fsr-direct.bat.
    exit /b 1
)
set "VODKA_CITY_CPU=1"
set "LARP_SUBRENDER_WORKERS=6"
set "LARP_THIN_THREADS=6"
"%~dp0run-fsr-city.bat" %*
