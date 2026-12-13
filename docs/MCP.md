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

## The Agents tab

The scope's **Agents** tab has the switch and the settings:

![The Agents tab: the MCP server's switch, settings to copy for Claude Code, Claude Desktop and Codex, the tools, and recent requests](images/agents.png)

- **MCP server: on / off.** Off, agents still connect but every tool answers
  that the server is switched off. `--no-mcp` starts the scope with it off.
- **Copy** buttons put the line for Claude Code, the JSON for Claude Desktop
  or a `.mcp.json` file, or the block for Codex's `config.toml` on the
  clipboard, already filled in with this machine's port and program path.
- **Recent requests** lists the last tool calls and whether each worked.

## The tools

| Tool | What it does |
|---|---|
| `status` | The dongle and its role; whether the other dongle is being heard, how strongly, and how many packets are lost; any message arriving right now; the lossless stream's progress. |
| `send_message` | Sends `text`. Plain by default: switches a receiving dongle to sending, sends, and switches it back. With `lossless: true` the text joins the lossless stream. |
| `receive_messages` | Messages read off the air, each with an index. `after` returns only newer ones; `wait_seconds` (up to 60) waits for one. |
| `set_role` | `receive`, `send`, `both` (send and receive at once) or `stop`. |
| `set_lossless` | Turns the lossless stream on or off on this machine, and puts the dongle in the `both` role. |

A received plain message says who read it: the scope, the receiving dongle,
or both. They read the same signal independently, so "scope and dongle" means
two decoders agree on the text. A letter that could not be made out is `?`.
A message with `verified: true` came on the lossless stream and is exact.

## Two ways to send

| | Plain | Lossless (`lossless: true`) |
|---|---|---|
| Text | A to Z, 0 to 9, spaces; 80 characters | any text; 80 UTF-8 bytes |
| Speed | about 2.3 s a character | about 2 minutes for each 12 bytes, per pass |
| If part of it is lost | the message is wrong or missing, and nothing says so | it is repeated until the other side confirms it |
| What the receiver gets | text, maybe with `?` | the exact text, in order, or nothing |
| Needs | nothing | `set_lossless` on at both ends, which puts both dongles in the `both` role |

Lossless is slow enough that `send_message` returns at once; `status` then
shows `confirmed_by_the_other_side` rising to the message's place in the
stream. Without the `both` role at both ends there is no way back for the
confirmation and the sender repeats without end.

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

- **Plain messages and the lossless stream are read one at a time.** With
  the lossless stream on, plain messages are not read; with it off, lossless
  ones are not. Both ends have to be in the same mode. **Encrypted Morse**
  must be off in the Radio scope tab for either to reach the agent.
- **Body sensing must be off** too; it starves the link the messages use.
- **The window can be hidden.** The scope keeps reading in the background.
- **Only this machine can connect.** The server listens on 127.0.0.1 and
  refuses requests that come from a web page. Anything else running on the
  machine can use it, and so can make the dongle transmit.
- `--mcp-port <n>` moves the server to another port (give the same option to
  `tools/mcp.sh`); `--no-mcp` turns it off.

## What has been checked

On one machine with one dongle (2026-12-13), through the HTTP endpoint and
through `tools/mcp.sh`, with a test client:

- the tools were listed, the status read, the dongle's role switched, and
  `MCP TEST` sent as a plain message; the dongle's own log shows it switch to
  sending, send the message and return to receiving, in 17 seconds;
- a message with a comma was refused with the reason;
- `set_role both` put the dongle in the sending-and-receiving role;
  `set_lossless` on and a lossless `send_message` of `Héllo, agent! 🙂`
  started the stream, and the dongle's log shows the first part going out.

Not yet checked: any message received through the tools from a second
machine, a lossless message confirmed over the air, and the server driven by
Claude Code or Codex themselves rather than by a test client. The handling of
received messages and of confirmations is covered by tests on generated
signals only.
