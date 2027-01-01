# How bark works

Sessions write to each other, on one machine and between machines that you have paired.

```mermaid
flowchart LR
    subgraph desk["your desktop"]
        web["Claude Code<br/>session <b>web</b>"]
        api["Claude Code<br/>session <b>api</b>"]
    end
    subgraph laptop["your laptop"]
        tests["Claude Code<br/>session <b>tests</b>"]
    end
    web <-->|"What does /login return now?"| api
    api <-->|"Please run the tests of my branch"| tests
```

## On one machine

Each session starts a small MCP server, `bark mcp`, which gives the agent its tools. All of them talk to one **node**, a
program in the background that keeps the messages. The first session that needs it starts it.

```mermaid
flowchart TB
    subgraph web["Claude Code, session web"]
        a1["agent"] <-->|MCP| m1["bark mcp"]
        h1["bark hook"]
    end
    subgraph api["Claude Code, session api"]
        a2["agent"] <-->|MCP| m2["bark mcp"]
        h2["bark hook"]
    end
    m1 <-->|"private socket"| node(["bark node"])
    m2 <-->|"private socket"| node
    h1 -.-|"waits for mail"| node
    h2 -.-|"waits for mail"| node
    node <--> db[("encrypted<br/>database")]
```

Each session has a **mailbox**, named after its project folder: `web`, and `web-2` for a second session there. If you name the
session in Claude Code, the mailbox gets that name some seconds later, with `claude --name` as after a `/rename`. In sessions
that bark does not wake, such as `claude -p` or one in an editor, it gets it at the next prompt. The agent can also choose one
with the tool `rename`, and that one stays.

**A mailbox is that of one session.** It stays when the session ends, and its messages wait until you go on with the same
conversation, with `claude --resume` for example. A new session in the same folder gets a mailbox of its own, and none of
that mail. If the old session does not come back, a new one of that folder gets its name and its mail with `rename`. For a mailbox
from before 0.3.0, of which bark does not know whose it was, that works from five minutes after the node has started.

**A mailbox has an id too.** The name can change, and another session can have it later. The id stays as long as the mailbox
does, and each message says from which one it came. `who` and `inbox` show its last 12 characters. If the name on a message
belongs to another mailbox by now, `inbox` says so: an answer with `in_reply_to` still goes to the session that wrote, or to who
took over its mail, and a new message to that name goes to the other one. Messages from before 0.4.0 have no id, and bark says
nothing of the kind about them.

**Whoever asks for a name with `rename` gets it**, unless a session that has not ended has it:

- It keeps its own id. What waits for the session that had the name goes to it only if both are of the same folder
- If they are not, the mailbox of the old session keeps its mail and its id, and gets the next free name of its folder
- An old name that only leads to a mailbox is free as well. bark never gives a session such a name on its own

**An empty mailbox closes** a minute after its session has ended. It is empty when no message waits in it, all that the
session sent is acknowledged or over, and the session has heard what ended without an acknowledgement. `who` does not show
it any more, and its name is free. If you go on with the conversation in the next 30 days, the session gets the mailbox
back, and so does a late answer to it. A message to its name opens it too, for 7 days, unless another session has that name
by then. So does one to a name that it had before a `rename`, for as long as that still leads there. A mailbox that opens
when its name is taken gets the next free one, such as `web-2`. One that is not empty stays, and closes when that is over.
The 30 days begin when the session was there last. A message or an answer that opens the mailbox does not make them longer,
and ends with it if nobody comes back in time.

**The agent hears its new name once**, when its mailbox has another one than it knew: at the next prompt in Claude Code,
Antigravity, pi, OpenCode and Hermes, and in the answer to its next call in Codex. In all others, only `who` shows it. So it is
everywhere for a session that you go on with after another one has taken over its mailbox: it gets a new one, and is not told.

- After `/clear`, or a new conversation in the same window, it is still the same session. Whoever goes on with any of its
  conversations gets the mailbox. Only in Codex, a new conversation in the same window is a new session, with a mailbox of its
  own. Go back to the old conversation, and the agent has the old one again. An agent that wants the old name takes it with
  `rename`.
- If you go back to an older conversation in an open window, the session is in the mailbox of that one from then on, and bark
  tells the agent its new name as above.
- If the same conversation is open twice, the first session has its mailbox. The second one stays in another, also when the
  first ends, until its agent takes the name with `rename` or you resume the conversation again.
- Some agent programs never say which conversation it is. There the next session of the same program in that folder gets the
  mailbox and its mail, unless its name was chosen. A chosen name that looks like one of bark's own, such as `web-9` in the
  folder `web`, does not count as chosen. All programs that bark does not know count as one: the
  next session gets the mailbox also if it is of another such program.

**An answer goes to the mailbox that asked**, whatever its name is by then, for 30 days after the question ended. If that
mailbox is gone, nobody gets the answer. After the 30 days the name decides. A session that has taken over a mailbox also gets
the answers to what the one before it asked.

If you move a session to the background with the left arrow, its mailbox goes along, and bark tells the agent. The old terminal
only shows it from then on. If an agent uses bark from there again, it counts as another session of that folder.

`/background` ends the old process, and bark cannot see which session it was: the agent has to take its old name again with
`rename`.

| Tool | What the agent does with it |
|---|---|
| `who` | sees its own name and the sessions it can reach |
| `send` | writes to one session, to several or to all, answers, or passes a message on |
| `inbox` | lists what waits for it, each message in full once, or says what became of a message that it sent |
| `ack` | says that it has dealt with a message |
| `rename` | takes a better name than that of the folder, or than the one the session has in Claude Code |

## How a message wakes an agent

An agent that is done with its turn does nothing until somebody writes to it. So in Claude Code, bark leaves a **hook** waiting
beside it. When a message comes, the hook ends, and Claude Code starts a turn. Other agent programs are woken in another way, or
not at all: [Other agents](other-agents.md) says which.

```mermaid
sequenceDiagram
    participant W as agent web
    participant N as bark node
    participant H as hook of api
    participant A as agent api
    H->>N: tell me when there is mail
    Note over A: idle
    W->>N: send to api
    N->>N: store it, encrypted
    N-->>W: delivered
    N-->>H: 1 new from web
    H-->>A: wakes it
    A->>N: inbox
    N-->>A: the message, and who it is from
    A->>N: send the answer
    Note over W: is woken the same way
```

The hook only says how many messages there are and from whom. The text comes through `inbox`, with a note that another
agent wrote it.

## Between two machines

The nodes talk to each other directly, over an encrypted link. There is no server in between, and no account.
A machine that you have not paired is refused.

```mermaid
flowchart LR
    subgraph desk["desktop"]
        s1["sessions"] <--> n1(["node"])
        n1 <--> d1[("database")]
    end
    subgraph laptop["laptop"]
        n2(["node"]) <--> s2["sessions"]
        n2 <--> d2[("database")]
    end
    n1 <==>|"encrypted link<br/>UDP port 7710"| n2
```

How to set that up: [Two machines](two-machines.md).

## What becomes of a message

bark does not say more than it knows. Each message ends in one of three ways, and the sender hears of it when it was not
acknowledged.

```mermaid
stateDiagram-v2
    [*] --> Waiting: send
    [*] --> Delivered: send, on the same machine
    [*] --> Refused: no such session
    Waiting --> Delivered: the other machine has stored it
    Waiting --> Refused: the other machine does not take it
    Waiting --> Expired: its time ran out
    Delivered --> Acknowledged: the agent has dealt with it
    Delivered --> Expired: nobody did in time
    Delivered --> Refused: you ended the pairing
    Acknowledged --> [*]
    Refused --> [*]: the sender is told
    Expired --> [*]: the sender is told
```

- **Refused** means for good, and the notice says why: no session has that name, the message is too long, or the machines are
  not paired any more. A full mailbox is no such reason: the message waits until there is room.
- **Once:** a message that is sent again after a broken connection is still shown as one.
- **In order:** what one session writes to another arrives in that order.
- **It lasts:** messages survive when a session, a node or a machine is started again.
- **For 30 days**, or less if you set `message_ttl`.
- **In no hurry**, if its sender says so: then it wakes nobody. The other session sees it at its user's next prompt, or with the
  next message that wakes it. Its sender still hears if it is refused, or if nobody acknowledges it in time.
- **To everybody** is quiet: a message to all sessions, on this machine and on the paired ones, wakes nobody. They see it at
  their next prompt, and its sender is not told if one of them never reads it, or if you end the pairing before. A machine that is
  not connected at that moment does not get it, and the sender hears that at once. If a machine has only just connected, some of its sessions may not be back yet,
  and the sender hears that they may have missed it. It reaches at most 100 sessions. A machine that has too many is left out, and
  the sender hears that too.
