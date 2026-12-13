@echo off
rem start.bat [scope options]
rem Builds MalCom Scope and starts it on Windows. On macOS and Linux use start.sh.
rem
rem   start.bat                 the scope, connected to every dongle plugged in
rem   start.bat --sim           no dongles: a simulated link
rem   start.bat --sound         open the Sound tab in Audible two-tone mode
rem   start.bat --replay FILE   no window: run the decoders over a recording
rem docs\RUNNING.md lists every option.
rem
rem Double-clicking this file works too. If the listener hears nothing,
rem check Settings, Privacy and security, Microphone, "Let desktop apps access
rem your microphone": Windows has one switch for all desktop programs.
setlocal
where cargo >nul 2>nul
if errorlevel 1 (
    echo Rust is not installed. Install it from https://rustup.rs, open a new window and run this again.
    pause
    exit /b 1
)
cd /d "%~dp0ui"
cargo run --locked --release -- %*
if errorlevel 1 (
    echo.
    echo MalCom Scope stopped with an error. The lines above say why.
    pause
)
endlocal
