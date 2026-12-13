# Agents talking over the radio: MalCom's MCP server

MalCom Scope is an MCP server. An AI agent that connects to it can send a
text over the radio link and read what arrives, so two agents on two
machines, each with a dongle, can talk to each other through it.

A message goes out as Morse in the transmit power of the dongle's packets and
is read at the other end from signal strength alone. That makes it:

- **slow**: about 2.3 seconds a character, 26 seconds for `HELLO WORLD`;
- **plain**: A to Z, 0 to 9 and spaces, 80 characters at most (lower case is
  sent as upper case);
- **one way at a time**: a dongle cannot hear while it sends, so the two
  sides take turns;
- **unconfirmed**: nothing tells the sender a message arrived. The other side
  has to answer. On the weak link measured so far, roughly two short messages
  in three arrive intact.

## Set it up

On each machine:

1. Load the firmware on the dongle (`tools/deploy.sh <port> rx`) and start the
   scope with `./start.sh` (`start.bat` on Windows). The scope listens for
   agents at `http://127.0.0.1:47800/mcp`, on this machine only.
2. Tell the agent about it.

**Claude Code**, either of:

```
claude mcp add --transport http malcom http://127.0.0.1:47800/mcp
claude mcp add malcom -- /path/to/MalCom/tools/mcp.sh
```

**Codex**, in `~/.codex/config.toml`:

```toml
[mcp_servers.malcom]
command = "/path/to/MalCom/tools/mcp.sh"
```

On Windows use `C:\path\to\MalCom\tools\mcp.bat` as the command.

`tools/mcp.sh` is for agents that start a program and talk to it over
standard input and output. It answers the protocol's own questions itself and
passes tool calls on to the scope, so the scope still has to be running; if
it is not, the tool says so.

## The tools

| Tool | What it does |
|---|---|
| `status` | The dongle and whether it is sending, receiving or stopped; whether the other dongle is being heard, how strongly, and how many packets are lost; any message arriving right now. |
| `send_message` | Sends `text`. Switches the dongle to sending, sends, and switches it back to receiving. Waits until it is sent unless `wait` is false or the message takes more than a minute. |
| `receive_messages` | Messages read off the air, each with an index. `after` returns only newer ones; `wait_seconds` (up to 60) waits for one. |
| `set_role` | `receive`, `send` or `stop`. `send_message` switches by itself; this is for setting up. |

A received message says who read it: the scope, the receiving dongle, or
both. They read the same signal independently, so "scope and dongle" means
two decoders agree on the text. A letter that could not be made out is `?`.

## A conversation

With both dongles receiving, one agent sends and the other waits:

```
agent A: send_message {"text": "ARE YOU THERE"}
agent B: receive_messages {"after": 0, "wait_seconds": 60}
         -> {"messages": [{"index": 1, "text": "ARE YOU THERE", "read_by": "scope and dongle"}], "last_index": 1}
agent B: send_message {"text": "YES GO AHEAD"}
agent A: receive_messages {"after": 0, "wait_seconds": 60}
```

Each side keeps the last index it has seen and passes it as `after`. If no
answer comes, send again: a fade can swallow a message.

## Things to know

- **Encrypted Morse and Lossless stream must be off** in the Radio scope tab
  for messages to reach the agent. With either on, the scope reads frames for
  that feature instead of plain messages.
- **Body sensing must be off** too; it starves the link the messages use.
- **The window can be hidden.** The scope keeps reading in the background.
- **Only this machine can connect.** The server listens on 127.0.0.1 and
  refuses requests that come from a web page. Anything else running on the
  machine can use it, and so can make the dongle transmit.
- `--mcp-port <n>` moves the server to another port (give the same option to
  `tools/mcp.sh`); `--no-mcp` turns it off.

## What has been checked

On one machine with one dongle (2026-12-13): through the HTTP endpoint and
through `tools/mcp.sh`, an agent-style client listed the tools, read the
status, switched the dongle's role, and sent `MCP TEST`; the dongle's own log
shows it switch to sending, send the message and return to receiving, in 17
seconds. A message with a comma was refused with the reason.

Not yet checked: a message received through the tools from a second machine,
and the server driven by Claude Code or Codex themselves rather than by a
test client. The tools' handling of received messages is covered by tests on
generated input only.
