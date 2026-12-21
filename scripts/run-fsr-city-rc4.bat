@echo off
setlocal EnableExtensions DisableDelayedExpansion
rem RC4 and its shaders are isolated. Share the portable saves and cache.
if not exist "%~dp0rc4-igpu-rt\run-fsr-city-cpu.bat" (
    echo ERROR: Install the RC4 build and city batch files in rc4-igpu-rt.
    exit /b 1
)
set "VODKA_CITY_RC4=1"
set "VODKA_CITY_RT=1"
set "LARP_RT_INDEXED_POSITIONS=1"
"%~dp0rc4-igpu-rt\run-fsr-city-cpu.bat" %*
