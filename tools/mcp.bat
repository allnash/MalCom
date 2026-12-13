@echo off
rem mcp.bat: MalCom's MCP server for an AI agent on Windows, on standard input and output.
rem Give this file as the command of an MCP server in the agent's settings (docs\MCP.md).
rem MalCom Scope must be running on this machine, started with start.bat.
if not exist "%~dp0..\ui\target\release\malcom-ui.exe" (
    echo MalCom Scope has not been built yet. Run start.bat once and try again. 1>&2
    exit /b 1
)
"%~dp0..\ui\target\release\malcom-ui.exe" --mcp %*
