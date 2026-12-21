@echo off
setlocal EnableExtensions DisableDelayedExpansion
rem DUI hybrid city profile. Optional arguments: [--prepare] ["game directory"].
set "DUI_ROOT=%~dp0"
set "DUI_EXE=%DUI_ROOT%vodka-dui.exe"
if not exist "%DUI_EXE%" set "DUI_EXE=%DUI_ROOT%vodka.exe"
if exist "%DUI_EXE%" goto ready

rem From repo\DUI\scripts, use the installed copy with its own data and cache.
if not exist "%~dp0..\apps\larp\Cargo.toml" goto missing_runtime
for %%D in ("%~dp0..\..\..\DUI") do set "DUI_INSTALL=%%~fD"
if not exist "%DUI_INSTALL%\vodka-dui.exe" goto missing_runtime
if not exist "%DUI_INSTALL%\run-dui.bat" goto missing_runtime
"%DUI_INSTALL%\run-dui.bat" %*

:missing_runtime
echo ERROR: DUI runtime missing. Run this BAT from the portable DUI folder.
echo To build from source, see "Run DUI on Windows" in README.md.
exit /b 1

:ready
set "PREPARE_ONLY="
if /i "%~1"=="--prepare" (
    set "PREPARE_ONLY=1"
    shift
)
if not "%~2"=="" goto usage
if not "%~1"=="" set "LARP_GAME_DIR=%~f1"
if defined LARP_GAME_DIR goto validate_game

rem Prefer the portable launcher config, then a neighboring VODKA install.
for /f "usebackq delims=" %%G in (`powershell.exe -NoProfile -NonInteractive -Command "foreach ($file in 'launcher-config.json','..\vodka-win64\launcher-config.json','..\..\vodka-win64\launcher-config.json') { $cfg = Join-Path $env:DUI_ROOT $file; if (Test-Path -LiteralPath $cfg -PathType Leaf) { try { $path = (Get-Content -LiteralPath $cfg -Raw -Encoding UTF8 | ConvertFrom-Json -ErrorAction Stop).paths.gameDir; if ($path -and (Test-Path -LiteralPath (Join-Path $path 'game_scarlett_master.exe') -PathType Leaf)) { $path; break } } catch {} } }"`) do set "LARP_GAME_DIR=%%G"
if defined LARP_GAME_DIR goto validate_game
for /d %%G in ("%DUI_ROOT%..\..\*") do if exist "%%~fG\game\game_scarlett_master.exe" (
    if defined LARP_GAME_DIR goto ambiguous_game
    set "LARP_GAME_DIR=%%~fG\game"
)

:validate_game
if not defined LARP_GAME_DIR goto missing_game
for %%G in ("%LARP_GAME_DIR%") do set "LARP_GAME_DIR=%%~fG"
if not exist "%LARP_GAME_DIR%\game_scarlett_master.exe" goto missing_game
set "LARP_DATA_DIR=%DUI_ROOT%data"
set "LARP_CACHE_DIR=%DUI_ROOT%cache"
if defined DUI_CACHE_DIR for %%C in ("%DUI_CACHE_DIR%") do set "LARP_CACHE_DIR=%%~fC"
set "LARP_SHADER_REPLACE=%DUI_ROOT%shader-replace"
for %%S in (08e50a381bf0a55d 0fa0a1fcb90a8d21 381ef16494cc782d 41d9434155880e8a 6d7fe7745ab9c6d8 8e5d070d8d4793ea) do if not exist "%LARP_SHADER_REPLACE%\%%S.compute.dxil" (
    echo ERROR: Missing %%S.compute.dxil. Install the matching DUI shader-replace folder.
    exit /b 1
)
set "LARP_FSR_PATH=%DUI_ROOT%fsr"
if not exist "%LARP_FSR_PATH%\amd_fidelityfx_loader_dx12.dll" set "LARP_FSR_PATH=%LARP_GAME_DIR%\bin\fsr"
for %%F in (loader upscaler framegeneration) do if not exist "%LARP_FSR_PATH%\amd_fidelityfx_%%F_dx12.dll" (
    echo ERROR: Missing amd_fidelityfx_%%F_dx12.dll. Install the FidelityFX runtime in fsr.
    exit /b 1
)

rem Render at 720p on the discrete card. Upscale, interpolate and present on the iGPU.
set "LARP_FSR_IGPU=1"
set "LARP_FSR_DIRECT=1"
set "LARP_FSR_DIRECT_HUD=1"
set "LARP_RESOLUTION=1280x720"
set "LARP_HDR=0"
set "LARP_ULTRAWIDE=0"
set "LARP_UPSCALER=fsr"
set "LARP_UPSCALER_SCALE=1.0"
set "LARP_SHARPENER=rcas"
set "LARP_FRAME_GENERATOR=fsr"
set "LARP_FRAME_GENERATION=2x"
set "LARP_XESS_FG=0"
set "LARP_FRAME_RATE=24"
set "LARP_REFLEX=boost"

rem City CPU and streaming settings. Leave the VRAM target under runtime control.
set "LARP_SUBRENDER_WORKERS=6"
set "LARP_THIN_THREADS=6"
set "LARP_CROWD_DENSITY=0.50"
set "LARP_TRAFFIC_DENSITY=0.50"
set "LARP_DRAW_SCALE=0.80"
set "LARP_TEXTURE_DETAIL=2"
set "LARP_KEPT_MIPS_MB=96"
set "LARP_ADAPTIVE_MIP_LIMITS=1"
set "LARP_DSTORAGE_STARVATION_GUARD=1"
set "LARP_RT=hardware"
set "LARP_RT_INDEXED_POSITIONS=1"
set "LARP_LAZY_PIPELINES=0"
set "LARP_PERF_OVERLAY=1"
set "LARP_LOG=info"
if not exist "%DUI_ROOT%logs\" mkdir "%DUI_ROOT%logs" || exit /b 1

pushd "%DUI_ROOT%" || exit /b 1
if defined PREPARE_ONLY goto prepare
set "LARP_LOG_FILE=%DUI_ROOT%logs\fsr-city-rc4.log"
if exist "%LARP_LOG_FILE%" copy /y "%LARP_LOG_FILE%" "%LARP_LOG_FILE%.previous" >nul
"%DUI_EXE%" run "%LARP_GAME_DIR%\game_scarlett_master.exe" --execute --console series-s
goto finished

:prepare
set "LARP_LOG_FILE=%DUI_ROOT%logs\prepare-rc4.log"
"%DUI_EXE%" prepare-shaders "%LARP_GAME_DIR%" --prepare-mode full

:finished
set "DUI_EXIT=%ERRORLEVEL%"
popd
exit /b %DUI_EXIT%

:ambiguous_game
echo ERROR: Multiple game folders found. Specify the folder explicitly.
goto usage

:missing_game
echo ERROR: The folder containing game_scarlett_master.exe was not found.
:usage
echo Usage: %~nx0 [--prepare] ["path-to-game-folder"]
exit /b 1
