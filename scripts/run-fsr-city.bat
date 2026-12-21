@echo off
setlocal EnableExtensions DisableDelayedExpansion
rem Optional direct-display profile for CPU-heavy streets on a 144 Hz panel.
rem All overrides end with this launch. Keep the saved texture and draw settings.
if not exist "%~dp0run-fsr-direct.bat" (
    echo ERROR: Place run-fsr-city.bat beside run-fsr-direct.bat and vodka.exe.
    exit /b 1
)
rem Target 24 real frames per second, up to 48 with FSR interpolation.
set "LARP_FRAME_RATE=24"
set "LARP_CROWD_DENSITY=0.65"
set "LARP_TRAFFIC_DENSITY=0.65"
if "%VODKA_CITY_CPU%"=="1" (
    set "LARP_CROWD_DENSITY=0.50"
    set "LARP_TRAFFIC_DENSITY=0.50"
)

rem Limit unused cached textures. Allow extra mip requests on consecutive
rem slow frames only when the runtime's memory pressure checks permit.
set "LARP_KEPT_MIPS_MB=96"
set "LARP_ADAPTIVE_MIP_LIMITS=1"
rem Let one reader catch up on aged requests on a shared 16-thread CPU.
set "LARP_DSTORAGE_STARVATION_GUARD=1"

rem Tail-chain to the same launcher, including its --prepare option.
"%~dp0run-fsr-direct.bat" %*
