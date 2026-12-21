@echo off
setlocal EnableExtensions DisableDelayedExpansion

rem Copy this file beside the experimental vodka.exe in its portable install.
rem Optional argument: the folder containing game_scarlett_master.exe.
set "VODKA_BIN=%~dp0"
set "VODKA_ROOT=%~dp0"
if "%VODKA_CITY_RT%"=="1" for %%D in ("%~dp0..") do set "VODKA_ROOT=%%~fD\"
if not exist "%VODKA_BIN%vodka.exe" (
    echo ERROR: Copy this batch file beside vodka.exe.
    exit /b 1
)

set "PREPARE_ONLY="
if /i "%~1"=="--prepare" (
    set "PREPARE_ONLY=1"
    shift
)
if not "%~1"=="" set "LARP_GAME_DIR=%~f1"
if defined LARP_GAME_DIR goto validate_game

rem Read only the game directory from the existing launcher configuration.
for /f "usebackq delims=" %%G in (`powershell.exe -NoProfile -NonInteractive -Command "$config = Join-Path $env:VODKA_ROOT '..\..\vodka-win64\launcher-config.json'; if (Test-Path -LiteralPath $config -PathType Leaf) { $game = (Get-Content -LiteralPath $config -Raw | ConvertFrom-Json).paths.gameDir; if ($game -and (Test-Path -LiteralPath (Join-Path $game 'game_scarlett_master.exe') -PathType Leaf)) { $game } }"`) do set "LARP_GAME_DIR=%%G"
if defined LARP_GAME_DIR goto validate_game

rem Discover the title in a neighboring folder without assuming its name.
for /d %%G in ("%VODKA_ROOT%..\..\..\*") do if exist "%%~fG\game\game_scarlett_master.exe" (
    if defined LARP_GAME_DIR goto ambiguous_game
    set "LARP_GAME_DIR=%%~fG\game"
)

:validate_game
if not defined LARP_GAME_DIR goto missing_game
for %%G in ("%LARP_GAME_DIR%") do set "LARP_GAME_DIR=%%~fG"
if not exist "%LARP_GAME_DIR%\game_scarlett_master.exe" goto missing_game

rem Keep persistent storage, derived cache and shaders in this portable install.
set "LARP_DATA_DIR=%VODKA_ROOT%data"
set "LARP_CACHE_DIR=%VODKA_ROOT%cache"
set "LARP_SHADER_REPLACE=%VODKA_BIN%shader-replace"
set "LARP_FSR_PATH=%VODKA_ROOT%fsr"
if not exist "%LARP_FSR_PATH%\amd_fidelityfx_loader_dx12.dll" set "LARP_FSR_PATH=%LARP_GAME_DIR%\bin\fsr"
if not exist "%LARP_FSR_PATH%\amd_fidelityfx_loader_dx12.dll" (
    echo ERROR: FidelityFX runtime missing. Place the runtime DLLs in fsr beside vodka.exe.
    exit /b 1
)

set "LARP_FSR_IGPU=1"
set "LARP_FSR_DIRECT=1"
set "LARP_FSR_DIRECT_HUD=1"
set "LARP_RESOLUTION=1280x720"
set "LARP_HDR=0"
set "LARP_UPSCALER=fsr"
set "LARP_UPSCALER_SCALE=1.0"
set "LARP_FRAME_GENERATOR=fsr"
set "LARP_FRAME_GENERATION=2x"
set "LARP_XESS_FG=0"
set "LARP_SHARPENER=rcas"
set "LARP_RT=hardware"
set "LARP_ULTRAWIDE=0"
set "LARP_LAZY_PIPELINES=0"
set "LARP_LOG=info"
if not exist "%VODKA_ROOT%logs" mkdir "%VODKA_ROOT%logs"
set "LARP_LOG_FILE=%VODKA_ROOT%logs\fsr-direct.log"
if "%VODKA_CITY_CPU%"=="1" set "LARP_LOG_FILE=%VODKA_ROOT%logs\fsr-city-cpu.log"
if "%VODKA_CITY_RT%"=="1" set "LARP_LOG_FILE=%VODKA_ROOT%logs\fsr-city-rt.log"
if "%VODKA_CITY_RC4%"=="1" set "LARP_LOG_FILE=%VODKA_ROOT%logs\fsr-city-rc4.log"
set "LARP_PERF_OVERLAY=1"

pushd "%VODKA_ROOT%" || exit /b 1
if defined PREPARE_ONLY goto prepare
rem Retain the previous session of this profile for local comparisons.
if exist "%LARP_LOG_FILE%" copy /y "%LARP_LOG_FILE%" "%LARP_LOG_FILE%.previous" >nul
"%VODKA_BIN%vodka.exe" run "%LARP_GAME_DIR%\game_scarlett_master.exe" --execute --console series-s
goto finished
:prepare
set "LARP_LOG_FILE=%VODKA_ROOT%logs\prepare-direct.log"
if "%VODKA_CITY_RT%"=="1" set "LARP_LOG_FILE=%VODKA_ROOT%logs\prepare-rt.log"
if "%VODKA_CITY_RC4%"=="1" set "LARP_LOG_FILE=%VODKA_ROOT%logs\prepare-rc4.log"
"%VODKA_BIN%vodka.exe" prepare-shaders "%LARP_GAME_DIR%" --prepare-mode full
:finished
set "VODKA_EXIT=%ERRORLEVEL%"
popd
exit /b %VODKA_EXIT%

:ambiguous_game
echo ERROR: Multiple game folders found. Specify the folder explicitly.
goto usage

:missing_game
echo ERROR: The folder containing game_scarlett_master.exe was not found.
:usage
echo Usage: %~nx0 [--prepare] ["path-to-game-folder"]
exit /b 1
