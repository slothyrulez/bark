# Settings

In `~/.config/bark/config.toml`. All of them are optional.

| Setting | | Default |
|---|---|---|
| `listen` | the address for paired machines, with a port if you want another one | none: bark opens no port |
| `message_ttl` | how long a message may wait, such as `"12h"` | `"30d"`, which is also the most |
| `message_max_bytes` | how long a message may be | 256 KiB, which is also the most |
| `mailbox_max_messages` | how many messages wait in one mailbox. Those of other machines fill at most half of it | 1000 |
| `forward_hops_max` | how often a message may be passed on, 1 to 16 | 8 |
| `files_max_bytes` | how large the files of one message may be together | 1 GiB |
| `files_from_a_machine` | how large all files may be together that are kept from one other machine | 4 GiB |
| `files_leave_free` | how much room on the disk stays free when files are copied or fetched | 2 GiB |
| `files_kept` | how long received files stay after their message has ended, such as `"12h"` | `"7d"`; at most `"30d"` |
