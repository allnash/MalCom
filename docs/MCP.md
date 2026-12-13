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

The scope's **Agents** tab has the server's controls and the settings:

- **Start MCP server / Stop MCP server.** Stop closes the port: agents can no
  longer connect until it is started again. `--no-mcp` starts the scope with
  the server stopped.
- **Port.** The port agents connect to, 47800 unless changed. Type another and
  press **Move to port** (or **Use port** while stopped). The choice is
  remembered for the next start; `--mcp-port <n>` on the command line wins.
  An agent's settings hold the port, so copy them again after changing it.
- **Copy** buttons put the line for Claude Code, the JSON for Claude Desktop
  or a `.mcp.json` file, or the block for Codex's `config.toml` on the
  clipboard, already filled in with this machine's port and program path.
- **MCP messages** lists what agents asked and were told: the time, the tool
  with its arguments, and the start of the answer; refusals are in amber. An
  agent connecting and asking for the list of tools are shown too.

A message an agent sends appears in the **Messages** panel at the right of
the window, marked "sent by an agent", in the same numbered list as
everything else sent and received.

## The tools

| Tool | What it does |
|---|---|
| `status` | The dongle and its role; whether the other dongle is being heard, how strongly, and how many packets are lost; any message arriving right now; the lossless stream's progress. |
| `send_message` | Sends `text`. Plain by default: switches a receiving dongle to sending, sends, and switches it back. With `lossless: true` the text joins the lossless stream. |
| `receive_messages` | Messages read off the air, each with an index. `after` returns only newer ones; `wait_seconds` (up to 60) waits for one. |
| `set_role` | `receive`, `send`, `both` (send and receive at once) or `stop`. |
| `set_lossless` | Turns the lossless stream on or off on this machine, and puts the dongle in the `both` role. |
| `announce` | Starts or stops repeating `ID <name>` between messages, so that the other side knows who is there. `name` sets this machine's name (letters and digits, up to 8). Puts a receiving dongle in the `both` role. Not while the lossless stream is on. |
| `set_speed` | `normal`, `fast` (2×) or `fastest` (3.3×): how fast this machine sends Morse. The receiver follows by itself when its firmware and scope are up to date. Faster needs a stronger link; see [Morse speed](RUNNING.md#morse-speed). |

To send through a particular USB dongle, call `status` and copy its exact
serial port from `dongles`. For example:

```
send_message {"port":"COM3","text":"N HERE"}
```

The choice applies to that call. An unavailable target returns an error.
Omitting `port` keeps the default behavior. `set_role` also accepts
`port`. For a lossless send, use the same port in `set_lossless` when
enabling it, in `send_message`, and in `status` to see that sender's
progress. The inbox and incoming signal readings cover the whole scope.
The network listener is configured separately with `--mcp-port`.

Each received message has an `index`, `from` and `seconds_ago`, and `times`
when the sender repeated it: a message heard again and again is one entry
whose `times` counts up, not a new index for each repeat. The index is
the message's number in this machine's mailbox, one list for everything sent
and received, so indices only go up and give the order. `from` is the sending
dongle: the name it announced with the end of its address, as in
`NILLI (dongle 85A4)`, or only `dongle 85A4` if it has not announced one.
`status` lists the dongles heard (`dongles_heard`) with their names, addresses
and signal. A message heard on the laptops' sound link is in the same list,
with `from` and `read_by` saying "sound link".

**The sound link.** `send_message` with `by_sound: true` plays the text
through this machine's speaker instead of sending it by radio: any text, up
to 120 UTF-8 bytes, a few seconds, with the preset chosen in the Sound tab.
`set_role` with `link: "sound"` sets the sound link's role: `receive` and
`both` switch the microphone on, `send` and `stop` switch it off. The first
time, a person has to allow the microphone in a macOS prompt. `status` gives
`sound_link` with its role and whether the speaker is playing. Sound is
handled by the scope's window, so it has to be open; a request it does not
take within six seconds is refused with that reason. A message by sound
carries the sender's ID (`NASH#12 Hi` on the air), given as `id` on a received
message; with both machines' sound links in the `both` role it is confirmed
by the other side and sent again up to three times until then. See
[IDs and confirmed delivery](RUNNING.md#laptop-sound-link).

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
  `tools/mcp.sh`); `--no-mcp` starts with it stopped. Both can be changed in
  the Agents tab while the scope runs.
- **Who a message is from** comes from the receiving dongle, which has to run
  firmware that reports the sender's address (reload it with
  `tools/deploy.sh`). With older firmware every sender is "the other dongle".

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

Added later the same day and tried with a test client on a simulated link
only: the request list in the Agents tab, a refused message shown there with
its reason, and the server on another port. The mailbox numbering, sender
names, the mailbox file and the request log are covered by tests.

Not yet checked: any message received through the tools from a second
machine, a lossless message confirmed over the air, an announced name heard
from another dongle, Stop and Move to port pressed in the window, and the
server driven by Claude Code or Codex themselves rather than by a test
client. The handling of received messages and of confirmations is covered by
tests on generated signals only.
