# Collection protocol

Word 0 announces whether recording is open. Each app owns one report word in 1 through 4. App IDs modulo the app count give distinct words for either zero-based or one-based IDs. A report of 1 acknowledges opening. A closed report sets bit `o` for each recorded object `o`. Bit zero is always clear in a set. The initial zero reports count as closed.

The collector opens recording and waits for every app to acknowledge. It then copies both fields of each published object, closes recording, and waits for every app's set. An app checks the phase at the start of every request, including `rest`. On opening it starts with its held set. It adds every acquisition and retains entries across drops. On closing it sends that accumulated set. Each transition needs a fresh report from every app because the previous transition required the opposite value. An app can keep working after reporting, even while the collector waits for another app.

Object 1 always exists. For other objects, word `8 + o` records publication. A successful `take` precedes publication, which precedes the app's answer. The collector clears publication before freeing and visits each candidate once. Immediate reuse therefore cannot lose the next allocation's publication.

## Safety

Consider the instant the collector stores the closing phase. Every app has been recording since before the first field scan. The reports cover all holders at that instant. They also cover any pending read or allocation that already obtained an object. Such a request must finish before the app can poll for closing again.

For any nonempty field at closing, either the collector copied its value or a writer installed it during recording. In the latter case the writer held the target, so the target appears in a report. This also covers a new object whose publication the collector missed. Its fields began empty and the app could only use it after publication.

Consequently, tracing the copied edges from the reports covers all objects reachable at closing, including through pending results. After closing, reads and writes can only propagate references already available to apps, and fresh allocations occupy slots outside the remaining sweep candidates. No unmarked candidate can become live before its free.

## Reclamation

Garbage present at collection start cannot subsequently be acquired by an app until freed. A drop received just before opening can leave a stale local holder in the opening report. The closing handshake forces that request to finish. By the next opening, all such holders are gone. Every reported object then comes from the original protected set or a fresh allocation. Fields of those objects can only point within that population, even if the collector copied them at different times. Any original garbage still allocated is therefore scanned and swept by the second collection. The test world retires each deadline at free so a later allocation of the same slot has its own lifetime.

## Step counts

Each app performs one phase load, at most one report store, and at most two operations for its request. Including the answer gives at most five steps. Reads use one get and writes use one put.

A collection needs at most two announcements, eight successful polls, fifteen publication checks, thirty-two field reads, thirty sweep operations and one answer. That totals 88 steps. Each failed poll adds one load and one pause, so a stretch without a pause can include at most one failed poll. With one app turn per pause, even allowing a separate turn for request arrival, each app can finish the current request and acknowledge in at most eight turns. Charging eight failed polls for each of the eight acknowledgments gives an upper bound of 216 collector steps under that schedule.
