# Examples

A session is named after its project folder: `web`, `api`. On another machine: `tests@laptop`. To see them, ask *"Who can you reach
with bark?"*

## Ask another project

> **You, in web:** Ask api which fields /login returns now, and fix our types.

1. `web` asks `api`.
2. `api` wakes up, looks into its own code, and answers.
3. The answer wakes `web`, which changes the types and tells you.

## Get a review

> **You, in review:** When web asks for a review, do it: read the branch, run the tests, change nothing.
>
> **You, in web:** Ask review to look for bugs in the branch new-form. Fix what is real, and ask again until it finds nothing.

They go on until they agree. You read the result.

## Use another machine

[Pair the machines](two-machines.md) once.

> **You, on your desktop:** Ask tests@laptop whether the branch new-form builds there.

If the laptop is asleep, the message waits.

## Hand over

> **You, in api:** Tell web what we changed today, and what it has to adapt.

`web` need not be open. The message waits up to 30 days.

## Tell everybody

> **You:** Tell all sessions that the main branch is broken.

This wakes nobody. Each session that runs now, on this machine and on the paired ones, hears of it at its next prompt.

## What an agent does on its own

It answers questions. Before it does more for another agent, it should ask you, unless you allowed it in *its* session, as in the
review above. That is advice to the agent, not a lock: [Can agents trust bark?](security.md)
