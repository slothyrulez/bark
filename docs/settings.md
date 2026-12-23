# Settings

In `~/.config/bark/config.toml`. All of them are optional.

| Setting | | Default |
|---|---|---|
| `listen` | the address for paired machines, with a port if you want another one | none: bark opens no port |
| `message_ttl` | how long a message may wait, such as `"12h"` | `"30d"`, which is also the most |
| `message_max_bytes` | how long a message may be | 256 KiB, which is also the most |
| `mailbox_max_messages` | how many messages wait in one mailbox. Those of other machines fill at most half of it | 1000 |
| `forward_hops_max` | how often a message may be passed on, 1 to 16 | 8 |
