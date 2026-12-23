# Examples

The names are those of your sessions. A session is called like its project folder: `web`, `api`. One on another machine has the name
of that machine too: `tests@laptop`. Ask any agent *"Who can you reach with bark?"* to see them.

## Ask another project

You work in `web`, and the API lives in another folder, where a session `api` is open.

> **You, in web:** Ask api which fields /login returns now, and fix our types.

1. `web` sends: *"Which fields does POST /login return now, and which can be missing?"* It ends its turn, or goes on with
   something else.
2. `api` wakes up, looks into its own code, and answers: *"`token` and `expires_at`, always. `refresh_token` only with
   `remember: true`."*
3. The answer wakes `web`, which changes the types and tells you.

`api` knows its project already, so `web` does not have to read it.

## A second pair of eyes

One agent writes, another one looks at it without knowing why it was written so.

> **You, in review:** When web asks you for a review, do it: read the branch, run the tests, change nothing.
>
> **You, in web:** Ask review to look for bugs in the branch new-form. Fix what is real, and ask again until it finds nothing.

They write to each other until they agree. You read the result.

## Another machine

[Pair the two machines](two-machines.md) once. Then their sessions reach each other as if they were on one.

> **You, on your desktop:** Ask tests@laptop whether the branch new-form builds there.

If the laptop is asleep, the message waits, and arrives when it is back.

## Hand over

> **You, in api:** Tell web what we changed today, and what it has to adapt.

`web` need not be open. The message is there when you start it the next time, for up to 30 days.

## Tell everybody

> **You:** Tell all sessions that the main branch is broken until I say so.

A message to all wakes nobody. Each session on this machine sees it at its next prompt.

## What an agent does on its own

**An agent answers questions by itself. Before it does more for another one, it should ask you.** bark tells it that a message never
counts as your approval. So if one agent is to work for another, say so in *its* session first, as in the review above, and say
what it may do.

That is advice to the agent and not a lock. What it can do at all, you decide in the permissions of Claude Code. More on that:
[Can agents trust bark?](security.md)
