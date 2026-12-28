# Concurrent tracing

Each app keeps two sets. The first is what it currently holds. The second starts as a copy of the first at each report and accumulates all nonzero results of reads and allocations. Dropping an object removes it only from the first set. Every request, including `rest`, polls the app's mailbox once after its heap operations.

Words 0 through 3 are mailboxes. The collector requests a report with 65536, outside the range of a 16-bit set. Only the addressed app can replace that request with a report. The collector consumes every report before sending the next round of requests. This prevents a delayed response from being mistaken for a later one, even across arbitrarily many collections.

For objects 2 through 16, word `4 + id` records registration. A new object starts empty and is registered before the app can share it. The collector clears registration **before** freeing, so reuse cannot race a late clear. Object 1 is permanent.

## Why the scan is safe

The collector reads both fields of object 1 and of each registered object. Only registered objects it saw during this pass are candidates for reclamation. Let T be the end of the scan, before any report requests for this collection. The collector then requests reports, waits for all of them, and follows the recorded edges from their union and object 1.

Each report covers the whole scan through T. The preceding report came before the scan started. A read or allocation that already obtained a result at T must record it before it can answer the report request. If an app polled too early to see the request, its history persists until the next poll.

Consider any nonempty field at T. If the collector saw that value, the recorded edge covers it. Otherwise a writer held the target sometime during the scan, so the target appears in a report. This also covers a source skipped as unregistered, since it had empty fields until registration and could only be written afterwards.

Thus the traced set contains the transitive closure of all app roots and pending results at T. After T, reads can only follow reachable edges, writes can only copy held values, and fresh allocations start empty and outside the outstanding sweep. No such step can introduce a reference to an unmarked candidate. The collector visits each candidate once.

## Why garbage goes

An object that is garbage at the beginning of a collection cannot be acquired again until freed. Even the closure from pending results excludes it. The first round may remember an earlier hold or an obsolete edge. By the end of that round every app has reset its history to the holdings at its report boundary. The next reports contain only objects accessible since the first round began, including fresh allocations. Every edge scanned in the second round from such objects also stays outside the original garbage that remains allocated. Consequently every remaining member of that garbage is a registered, unmarked candidate in the second sweep. The model retires obligations on free so reuse of a number starts a new lifetime.

## Operation bounds

A read has one get and a write has one put. The longest app path consists of take, registration, mailbox load, report store and done. It has no retry.

There are at most 47 scan operations, 4 signals, 4 successful mailbox loads, 30 sweep operations and one done. Each unsuccessful load adds a pause and a retry. With one app step per pause, even an app that just missed a signal can finish its current request and publish in the next within five turns. This gives a conservative bound of 126 collector steps. If an app stops, each subsequent failed poll still leads to a pause. Local tracing visits at most 16 objects.

## Verification scope

The exhaustive tests run the same request, operation and reply transitions as the line protocol. The scheduler chooses a thread at each shared operation and completion. For progress it requires each app to take at least one turn after a pause before resuming the collector. It offers idle rest calls at report requests and on required turns. The random tests also allow repeated polls while apps are stopped.

The searches use four objects for general requests, two-app handoff, paired requests on linked and isolated cycles, and reuse during sweeping. Separate searches partition the first app's request or the allocation choices to keep memory bounded. A four-app search uses a full 16-object chain with idle apps. The state limit is a failure guard. Every search must return Proved.
