# Two machines

You pair two machines once, with a code that works one time and for ten minutes:

```mermaid
sequenceDiagram
    actor You
    participant D as desktop
    participant L as laptop
    You->>D: bark invite laptop
    D-->>You: a code
    You->>L: bark join CODE desk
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
2. Restart its node, so that it reads this. Stop it with the command below, with the place of your bark. The sessions
   start it again by themselves, and no message is lost:

   ```
   pkill -u "$USER" -fx "$HOME/.cargo/bin/bark node --background"
   ```

3. Let UDP ports 7710 and 7711 through the firewall, or the port that you gave and the one after it. The second one is
   open only while an invite is.
4. Pair them:

```
bark invite laptop      # on one machine: shows a code and waits
bark join <code> desk   # on the other one
bark peers              # on both: is it connected?
```

An agent writes to a session there as `web@laptop`, with the name that this machine gave the other one. Messages wait
while the other machine is off. `bark unpair laptop` ends it.
