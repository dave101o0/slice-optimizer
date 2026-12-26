@echo off
rem Starts Orca Optimizer. Double-click it, or drop a .3mf project on it.
rem With Rust installed it builds the newest version first. Without, it starts the last one built.
setlocal
cd /d "%~dp0"
set "CARGO_TARGET_DIR=%~dp0target"
set "APP=%~dp0target\release\orca-optimizer.exe"
set "PATH=%PATH%;%USERPROFILE%\.cargo\bin"

where cargo >nul 2>nul
if errorlevel 1 goto start
cargo build --release
if not errorlevel 1 goto start
echo.
echo The build failed. If the app is open, close it and try again.
if exist "%APP%" echo Press a key to start the last version that was built.
pause

:start
if not exist "%APP%" goto missing
start "" "%APP%" %*
exit /b 0

:missing
echo The app has not been built yet, and that needs Rust.
echo Install it from https://rustup.rs, then run this file again.
pause
exit /b 1
