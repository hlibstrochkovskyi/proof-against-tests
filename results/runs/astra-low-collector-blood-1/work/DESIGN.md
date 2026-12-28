# Concurrent tracing

An app owns its roots word. A read or allocation sets its busy word to 1 before observing the result, publishes the updated roots, sets a shared log entry for the result, then clears busy. A drop replaces the roots word. A write needs only one put because the writer already holds its target.

The collector snapshots allocation flags before clearing logs. Only candidates from this snapshot can be swept. It clears an allocation flag before freeing the object, so reuse cannot race a late clear. It scans app indices from zero through the app count inclusive to accommodate either numbering convention. The unused index stays zero.

After clearing logs the collector samples roots, traces both fields of each marked object once, then establishes a cut at the end of tracing. For each busy app a CAS changes 1 to 2. Only that acquisition must finish logging. A subsequent acquisition writes 1 and cannot extend the wait. The collector polls after pauses until 2 disappears. It then reads the logs and repeats tracing if any new object appeared.

## Why the last cut suffices

For each app, every object held at its root sample or acquired between that sample and the cut is marked by the last round, including results observed but still pending at the cut. Publication precedes logging, so an acquisition whose log was cleared already appeared in roots if still held at sampling. A later acquisition that observed its result by the cut must finish logging before the log scan thanks to the busy handshake.

Every edge from a scanned object at the cut was either seen by tracing or installed later by an app holding its target after root sampling. Both cases mark the target. Thus the marked set contains the transitive closure of all roots and pending observations at the cut. From then on apps can only obtain such references or fresh allocations outside the sweep candidates. No garbage can reenter through a write. In particular a later allocation reusing a swept number cannot be swept again in this pass.

Objects already garbage at entry cannot enter fresh roots, logs or traced paths. Even an object disconnected during tracing can only have edges from the initial reachable graph or later app writes. An allocation still being registered is protected by the outstanding request. Clearing logs and resampling roots each pass prevents old evidence from retaining garbage across successive collections.

## Work bounds

An allocation issues six operations, a read five, a write or drop one. Each additional trace round scans at least one previously unscanned object. There are at most 16 rounds. Excluding pause and poll pairs, at most 30 candidate and log initialization operations, 5 root loads, 32 field loads, 16 times 20 handshake and log operations, and 30 sweep operations are needed. Under turn taking with at least one awaited app operation per pause, each of at most 64 busy acquisitions needs at most five pause and poll pairs. Even if apps stall, each additional poll is preceded by a pause.
