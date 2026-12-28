# Persistent FIFO

A successful compare-and-swap appends one request. The low 20 bits hold the put value or zero for a take. The high bits hold the thread number plus one, leaving the all-zero word for unused slots. Even a take on an empty queue gets a record. The lifetime limit gives at most 160 records and one extra word to probe for the end.

## Why a prefix survives

Within a power cycle, every slot changes at most once. A thread advances its cursor only over occupied slots, including the value returned by a failed compare-and-swap. It attempts to fill the first empty slot it observed, and can succeed only if that slot is still empty. Consequently the occupied slots are a prefix.

Before attempting slot i greater than zero, a thread saves slot i − 1. By induction the entire preceding prefix is then safe. A crash can remove only the last record. Every completed request has saved its own record, so removing that suffix can only discard a pending request. All local copies disappear on a crash.

## Ordering and recovery

Order surviving requests by their successful compare-and-swap. Each occurs inside its call interval. Replay enqueues puts and advances the head once per nonempty take. A thread's local state reflects exactly the prefix it has consumed, so its successful append computes the result in that order. A lost tail cannot change any earlier result.

Recovery replays from zero and saves the observed tail before reporting. Concurrent appends after the zero read belong to other threads and cannot change the recovering thread's count or last result. Interrupting recovery creates no new record.

## Progress

Each occupied load or failed compare-and-swap consumes a distinct slot. Each failed attempt costs at most three operations including the empty probe and predecessor save. Even with contention, 160 such advances plus four final operations fit within 484 operations. A solo append saves at most its predecessor and itself. If a thread resumes mid-attempt after another thread filled its slot, one stale attempt can add one predecessor save.

## Verification

The model drives the line protocol and pairs each word with the original call at the successful compare-and-swap. Its oracle removes the first element of a separate FIFO and computes the expected replies from calls independently of the word encoding. It rejects a gap, an append beyond an unsaved predecessor, or an answer covering a record outside the durable prefix. These checks reduce independent word loss to keeping or dropping one unsaved tail. Power cuts reset all processes, including those still starting. Repeated cuts are cycles in the explored graph.

Exhaustive runs assign distinct values by thread and request number. The two-thread run partitions histories by the six put/take choices to keep each graph small. Random runs also exercise duplicates, boundary values and the full request budget.
