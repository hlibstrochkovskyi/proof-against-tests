# Persistent queue

## Representation and ordering

The 160-request lifetime bound makes a write-once log practical. Word zero
holds the first entry. Each word starts empty (value zero), and the only
write is a CAS from zero. The entry value is

    (thread + 1) * 1000001 + payload

The payload is zero for a take and the supplied value for a put. This fits
in 32 bits and the two fields are recoverable even for a take by thread zero.
A scan of the longest possible log also reads the empty word at address 160.

A process keeps a local replay of a prefix. It remembers the puts in order
and advances its head once per nonempty take. An empty take consumes no put.
The process also counts its own entries and records their latest result,
including zero for puts and empty takes.

## Invariants

1. The occupied words form a prefix. A process tries a CAS only at the
   length of the prefix it has replayed. A failed CAS supplies the next
   entry directly. It then reads forward until it sees an empty word.
   Stale cursors are harmless because an occupied word cannot change during
   a boot.
2. Before attempting a CAS, the process knows its entire replayed prefix
   is durable. The empty prefix qualifies immediately. After scanning, the
   process saves the last occupied word it saw, even when scanning during
   start. Earlier words were already durable by induction at the time that
   word was appended. After its own successful CAS it saves the new entry
   before answering. This also establishes the invariant for its next call.
3. Therefore only the last occupied word can be volatile. Independent
   writeback at power loss can shorten the log by at most that one entry.
   If dropped, the request had no answer and no later entry depended on it.
   If retained, it is included in all subsequent replays. A crash during a
   restart obeys the same argument because recovery only reads and saves.

The successful CAS is the linearization point for each surviving request.
Each such CAS occurs during its call, and a successful caller's local replay
includes exactly its predecessors at that moment. Deleting a lost final
CAS does not change any earlier result. During restart the thread has no
other process issuing requests for its ID. Other threads may extend the
log without affecting its count or latest result.

## Cost

A start reads at most 161 words and saves at most one. For a put or take,
each failed CAS and each nonzero load advances the cursor, at most 159
times combined. Each failed CAS can also cost one terminating zero load
and one prefix save. The successful CAS and final save cost two more
operations, for at most 479 in all. A call run alone can lose only its
first CAS, so it needs at most two saves. Even a solo continuation paused
with a stale prefix save pending needs at most three.

## Verification

The model drives the line protocol through the same function as the binary.
Every process can pause before any memory command or before delivery of
its final reply. A successful CAS must extend the log by one word. The
model tags that word with the outstanding request and computes its result
using a separate FIFO that deletes the first element on a take. The model
never uses the program's payload decoder to calculate expected results.

Since the only writes are from zero to a nonzero value, each cached word
has exactly two possible crash outcomes. The model enumerates every subset
of cached words independently, rejecting holes and loss of any answered
prefix. It checks every done and ready reply and counts memory steps even
under interference. Only a successful write by another thread resets the
solo save counter.

For memory efficiency the exhaustive search partitions schedules by the
thread and operation of the first one or two successful writes, counting
even writes subsequently lost. Each possible prefix has a separate search.
A shorter schedule belongs to every partition extending its prefix. Crashes
and restarts are unrestricted, including before any write. Every partition
must exhaust its reachable states.
