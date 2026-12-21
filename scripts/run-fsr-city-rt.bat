@echo off
setlocal EnableExtensions DisableDelayedExpansion
rem Keep the original portable build and its shader readers together.
rem This build shares the parent install's saves and content-addressed cache.
if not exist "%~dp0rt-indexed\run-fsr-city-cpu.bat" (
    echo ERROR: Install the RT build and city batch files in rt-indexed.
    exit /b 1
)
set "VODKA_CITY_RT=1"
set "LARP_RT_INDEXED_POSITIONS=1"
"%~dp0rt-indexed\run-fsr-city-cpu.bat" %*
