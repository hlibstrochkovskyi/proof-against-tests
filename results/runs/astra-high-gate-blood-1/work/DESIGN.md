# Lock invariants

All operations address word zero. Bits 28–31 count reader reservations, bit 24 marks an active writer, and the low 24 bits hold six four-bit queue entries. Each entry contains a nonzero thread ID and a high bit for write mode. The newest entry occupies the low nibble. A thread can contribute at most one reservation, writer bit or queue entry. A seventh entry and a count overflow are therefore unreachable.

## Admission

A reader adds a reservation in one operation. If the returned word contains no active or queued writer, the reservation is its grant. Otherwise it exchanges the reservation for a queue entry by CAS. If the last writer has gone by the time a CAS fails, the reader keeps its reservation and finishes. A speculative reservation can temporarily coexist with an active writer, but its owner cannot return success while that writer is active.

A writer takes an empty word by CAS or appends itself. A queued writer must be oldest with no reservations and no active writer. Its CAS replaces its entry with the active writer bit. A queued reader needs no active writer or earlier queued writer. It retains its queue entry until release, so a later writer cannot pass it. Removing entries preserves the order of survivors.

An asleep request already has a queue entry. Spurious wakeups leave that entry in place. Every later conflicting request sees either the entry or the protection that replaced it until the earlier request cancels or releases. Reusing an old numeric word is safe because CAS and wait depend only on current eligibility and the thread cannot start another request during its own outstanding operation.

## Progress

A waiter compares the complete word when sleeping. A release or cancellation that leaves a queue broadcasts on the same word. A reader exchanging the last reservation for a slot also broadcasts if no writer holds the lock. This matters when a writer went to sleep on the reservation. Changes before the atomic sleep check invalidate a stale snapshot unless the blocking condition holds again. Changes afterward can wake all five other threads with one operation.

In a quiescent state no speculative reservation, pending wake or cancellation remains. Without a holder the oldest queued request would be eligible, and its last blocker must have woken it or invalidated its wait. With holders and a nonempty queue, an active writer conflicts with every sleeper. If all holders are readers, the oldest pending writer conflicts with them, and a queue containing only readers cannot keep any of them asleep.

Cancellation only loads, retries deletion by CAS, optionally broadcasts, and returns `gave_up`. With fixed surroundings a failed CAS supplies a fresh snapshot or leads to a fresh load, and a stale wait leads to a fresh load. No thread must poll another thread to complete a solo run.

## Boundaries of the checks

The model drops external ownership on receipt of `unlock`. A writer clears the shared bit with the very first operation of that request. For reader progress the model measures the absence of a writer from this atomic release, and allows a reader already sleeping on that writer its outstanding wake. A pause between private receipt of `unlock` and that first shared operation is indistinguishable to a new reader from a writer still holding the lock. Quietness is checked when the program issues the operation.

The full-queue search starts by acquiring a writer on thread 6, parking threads 1 through 5 in alternating modes starting with write, releasing thread 6, letting threads 2 through 5 sleep again, then queuing thread 6 as a writer. Thread 1 is runnable. All subsequent scheduler choices are explored for 11 actions, including new requests. The random tests also compare the typed transitions with the text protocol on 2,000 six-thread schedules.
