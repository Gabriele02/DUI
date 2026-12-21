@echo off
setlocal EnableExtensions DisableDelayedExpansion
rem Standalone DUI profile. Keep data, cache and logs beside this build.
for %%F in (vodka.exe run-fsr-city-cpu.bat run-fsr-city.bat run-fsr-direct.bat) do (
    if not exist "%~dp0%%F" (
        echo ERROR: Missing %%F in the DUI portable folder.
        exit /b 1
    )
)
if not exist "%~dp0shader-replace\08e50a381bf0a55d.compute.dxil" (
    echo ERROR: Install the matching DUI shader-replace folder beside vodka.exe.
    exit /b 1
)
rem The older side-by-side profile uses VODKA_CITY_RT to select parent storage.
set "VODKA_CITY_RT="
set "VODKA_CITY_RC4=1"
set "LARP_RT_INDEXED_POSITIONS=1"
"%~dp0run-fsr-city-cpu.bat" %*
