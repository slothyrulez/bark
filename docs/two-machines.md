# Two machines

You pair two machines once, with a code that works one time and for ten minutes:

```mermaid
sequenceDiagram
    actor You
    participant D as desktop
    participant L as laptop
    You->>D: bark invite laptop
    D-->>You: a code
    You->>L: bark join desk, and the code
    L->>D: is this the machine that made the code?
    D-->>L: yes, proven by its key
    L->>D: the secret from the code, and my keys, signed
    D->>D: right, not used, not too old
    D-->>L: paired
    L->>D: confirmed
    Note over D,L: each keeps the other's keys
```

1. Name the address that others reach each machine at in its `~/.config/bark/config.toml`, such as
   `listen = "192.168.1.5"`. An address of a VPN is a good choice.
2. Run `bark restart`, so that its node reads this. The sessions connect again by themselves, and no message is lost.
3. Let UDP ports 7710 and 7711 through the firewall, or the port that you gave and the one after it. The second one is
   open only while an invite is. One of the two machines is enough, if [that one invites](#which-networks-work).
4. Pair them:

```
bark invite laptop      # on one machine: shows a code and waits
bark join desk          # on the other one: asks for the code
bark peers              # on both: is it connected?
```

Whoever has the code can pair, so `bark join` asks for it: in the command line it would stay in the history of the shell, and
other users of the machine could see it while the command runs. A script gives it as the input, or as `bark join CODE desk`.

An agent writes to a session there as `web@laptop`, with the name that this machine gave the other one. Messages wait
while the other machine is off. `bark unpair laptop` ends it.

## Files

An agent [sends files](reference.md#kinds-of-message) to a session on another machine as it does here. They go straight from one
machine to the other, over a connection of their own.

- **What a session writes to the same session after them waits until they are there,** because messages arrive in the order in which they
  were sent. On a slow line that can take hours. Messages to or from other sessions go past.
- **They are read when the other machine fetches them,** not when they are sent: bark makes no copy on the machine of the sender. If a
  file or its folder has changed by then, is gone, or is a link now, the message is refused and its sender gets a notice. Then send it
  again.
- **If the network, a machine or its node goes away in the middle,** it goes on later with what is missing. The message arrives when all
  of its files are there and right, and never with a part of them.
- **One message with files at a time** goes from one machine to another. The next ones with files wait for it.
- **Without room on the other machine** the message is held back, and tried again until its time is over. `bark log` on the machine of the
  sender says so. Two [settings](settings.md) of the machine that gets it decide that: `files_leave_free`, and `files_from_a_machine`
  for all that it keeps from yours. What is by itself larger than the second one, or than `files_max_bytes`, is refused for good.
- **On a very slow line** messages come late while files are on their way, by minutes at 14 KB a second. There, files with large messages
  beside them may never arrive. The message with the files then ends when its time is over, and its sender gets a notice. At 28 KB a
  second both arrived, a large message after up to 44 seconds. This was measured on a made-up line, not on a real one.
- **`bark unpair`** stops what is on its way, and what is there only in part is deleted.

## Which networks work

The two machines talk to each other directly. bark uses no relay and no server of anybody else, so nobody in between can help
them to find each other. At least one of them has to be able to reach the other at the address in its `listen`.

| Between the machines | |
|---|---|
| The same local network, also Wi-Fi | works, with the addresses that they have there |
| A VPN, such as Tailscale | works, with the addresses of the VPN, wherever the machines are |
| The internet, without a VPN | only if each machine has a public address of its own, and one of them lets the UDP ports in |

Without a VPN, a machine at home usually has no public address: its router has it. **To open a port in the router does not
help.** bark listens only on an address that the machine itself has, and pairs only if the other one sees it at that address. Take
a VPN then.

**With a firewall on one machine** that lets nothing in, the other one invites: run `bark invite` where the ports are open, and
`bark join` behind the firewall. The one behind it connects to the other, and messages go both ways. If both let nothing in,
open the ports on one of them.

**If the network goes away for a while**, messages wait, and go out when it is back.

### When an address changes

bark does not notice where a paired machine has moved. Both then say `not connected` in `bark peers`, and messages wait. If the
machine gets its old address back, they connect again by themselves. Otherwise:

1. On the machine that has moved, set `listen` to the new address and run `bark restart`.
2. Pair the two again with `bark invite` and `bark join`, and the same names. That stores the new address.

Do not run `bark unpair` before: it ends the messages that wait. An address that stays spares you this: one of a VPN, or one that
your router always gives to the same machine.

### What nobody has tried yet

- An address that changes while the machines are paired, in daily use
- A guest network. Many keep devices apart, and then the machines cannot reach each other there without a VPN
- A Mac on Wi-Fi
