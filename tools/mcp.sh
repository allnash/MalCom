#!/bin/bash
# mcp.sh: MalCom's MCP server for an AI agent, on standard input and output.
#
# Give this file as the command of an MCP server in the agent's settings
# (docs/MCP.md has the lines for Claude Code and Codex). MalCom Scope must be
# running on this machine, started with ./start.sh: the scope has the dongle,
# and this passes the agent's requests on to it.
#
# Nothing may be written to standard output here except by the program: the
# agent reads that as the protocol.
HERE=$(cd "$(dirname "$0")/.." && pwd)
for BIN in \
    "$HERE/ui/target/apps/MalCom Scope.app/Contents/MacOS/malcom-ui" \
    "$HERE/ui/target/release/malcom-ui"; do
    [ -x "$BIN" ] && exec "$BIN" --mcp "$@"
done
echo "MalCom Scope has not been built yet. Run ./start.sh once in $HERE and try again." >&2
exit 1
