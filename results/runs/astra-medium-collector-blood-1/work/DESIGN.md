# Collection protocol

Each app has one mailbox in words 0 through 3. App IDs modulo the number of apps give distinct slots for either consecutive numbering convention. Objects 2 through 16 use words 6 through 20 for allocation records. Object 1 is permanent.

An app polls its mailbox once at the start of every request, including rest. The collector writes an odd number to request a reset (1) or report (3). The app replies with an even object mask, using bit i for object i and ignoring null. The collector waits for all replies before sending another signal. An app only replies to a signal once, so a delayed reply cannot overwrite a later signal.

A reset starts a local log with the current roots. Every read and allocation adds its result to that log. A drop only removes the root from the current set. A report publishes the accumulated log. No app waits for any other thread.

## Why the trace covers live objects

Between the two handshakes the collector reads the allocation records and both fields of each recorded object. Consider the instant the scan ends, before any report signal.

* Every object held then was held at reset or acquired since. The next report covers both cases. This includes a suspended read or allocation that already saw a result, since the app finishes that request before it can poll for a report.
* Each edge at that instant was either observed by the scan or installed afterwards by a writer holding its target. That writer's report covers the target even if the writer drops it. Objects missed by an allocation check start empty, so every edge in them also has this writer guarantee.
* Closing the reports under scanned edges therefore covers the entire live graph and pending results. Later reads can only follow reachable edges, writes can only copy held references, and new allocations cannot be scan candidates. Thus no unmarked candidate can be acquired during sweep.

The collector clears an allocation record before freeing the object. Only a later take can publish that record again. The collector tests each candidate once and never sweeps the same number twice in one round.

## Garbage and progress

An initially unreachable component outside pending results cannot gain an incoming edge from a reachable object. No app can acquire a reference into it. Logs reset after collection starts, and the scan follows edges only from marked objects. Consequently that garbage is swept in the current collection. The test oracle allows the specified extra round and cancels an obligation on free, even if the number is later reused.

Each app request uses at most a poll, a reply store, a take and an allocation store, then its answer. The collector uses at most 16 handshake stores and successful loads, 15 allocation checks, 32 field reads, 30 sweep operations and its answer. Each failed poll adds one load and one pause. If each app takes one step per pause, even an app just past its poll can finish its request and acknowledge in at most six turns. The model also checks the consecutive step limit independently. An app stopped indefinitely can delay a handshake, with a pause on every retry.
