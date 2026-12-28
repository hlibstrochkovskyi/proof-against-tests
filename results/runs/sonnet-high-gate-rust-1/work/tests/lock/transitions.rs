use solution::state::{Holders, Lock, Mode, THREADS, ThreadId, Waiter, release_delta};

fn queues(prefix: &mut Vec<Waiter>, all: &mut Vec<Vec<Waiter>>) {
    all.push(prefix.clone());
    for thread in ThreadId::ALL {
        if prefix.iter().all(|w| w.thread != thread) {
            for mode in [Mode::Read, Mode::Write] {
                prefix.push(Waiter { thread, mode });
                queues(prefix, all);
                prefix.pop();
            }
        }
    }
}

fn word(holders: u32, queue: &[Waiter]) -> u32 {
    queue.iter().enumerate().fold(holders, |word, (k, w)| {
        let write = u32::from(w.mode == Mode::Write) * 8;
        word | ((w.thread.number() | write) << (7 + 4 * u32::try_from(k).unwrap()))
    })
}

fn readers(holders: Holders) -> Vec<ThreadId> {
    match holders {
        Holders::Readers(set) => ThreadId::ALL
            .into_iter()
            .filter(|&t| set.contains(t))
            .collect(),
        Holders::Free | Holders::Writer => Vec::new(),
    }
}

fn check_promotion(before: Lock, after: Lock) {
    let old: Vec<Waiter> = before.queue.waiters().collect();
    let new: Vec<Waiter> = after.queue.waiters().collect();
    let granted = &old[..old.len() - new.len()];
    assert_eq!(new, old[granted.len()..], "the queue lost its order");
    let mut expected = readers(before.holders);
    expected.extend(
        granted
            .iter()
            .filter(|w| w.mode == Mode::Read)
            .map(|w| w.thread),
    );
    expected.sort_by_key(|t| t.number());
    assert_eq!(readers(after.holders), expected);
    let writers = granted.iter().filter(|w| w.mode == Mode::Write).count();
    if writers > 0 {
        assert_eq!((granted.len(), writers), (1, 1));
        assert_eq!(before.holders, Holders::Free);
    }
    assert_eq!(
        after.holders == Holders::Writer,
        before.holders == Holders::Writer || writers == 1
    );
    if before.holders == Holders::Writer {
        assert_eq!(granted, []);
    }
    if let Some(head) = new.first() {
        match after.holders {
            Holders::Free => panic!("a waiter is stuck behind nobody"),
            Holders::Writer => {}
            Holders::Readers(_) => assert_eq!(head.mode, Mode::Write),
        }
    }
}

#[test]
fn every_lock_state_of_six_threads_moves_correctly() {
    let mut all = Vec::new();
    queues(&mut Vec::new(), &mut all);
    let mut states = 0u32;
    for queue in &all {
        let free: Vec<ThreadId> = ThreadId::ALL
            .into_iter()
            .filter(|&t| queue.iter().all(|w| w.thread != t))
            .collect();
        let reader_sets = (0u32..1 << free.len()).map(|mask| {
            free.iter()
                .enumerate()
                .filter(|(k, _)| mask & (1 << k) != 0)
                .fold(0, |bits, (_, t)| bits | (1 << t.number()))
        });
        let writer = (!free.is_empty()).then_some(1);
        for holders in reader_sets.chain(writer) {
            states += 1;
            let bits = word(holders, queue);
            let lock = Lock::decode(bits);
            assert_eq!(lock.encode(), bits);
            assert_eq!(lock.queue.waiters().collect::<Vec<_>>(), *queue);
            check_promotion(lock, lock.promoted());
            check_releases(bits, holders, queue);
            check_join_and_leave(lock, queue, &free);
        }
    }
    assert!(states > 100_000, "{states}");
}

fn check_releases(bits: u32, holders: u32, queue: &[Waiter]) {
    if holders == 1 {
        for thread in ThreadId::ALL {
            let after = bits.wrapping_add(release_delta(thread, Mode::Write));
            assert_eq!(after, word(0, queue));
        }
        return;
    }
    for thread in ThreadId::ALL {
        if holders & (1 << thread.number()) != 0 {
            let after = bits.wrapping_add(release_delta(thread, Mode::Read));
            assert_eq!(after, word(holders & !(1 << thread.number()), queue));
        }
    }
}

fn check_join_and_leave(lock: Lock, queue: &[Waiter], free: &[ThreadId]) {
    for &thread in free {
        let held = match lock.holders {
            Holders::Readers(set) => set.contains(thread),
            Holders::Free | Holders::Writer => false,
        };
        if held || queue.len() == THREADS {
            continue;
        }
        for mode in [Mode::Read, Mode::Write] {
            let me = Waiter { thread, mode };
            let mut longer = queue.to_vec();
            longer.push(me);
            let appended = Lock::decode(word(lock.encode() & 0x7F, &longer));
            assert_eq!(lock.joined(me), appended.promoted());
            check_promotion(appended, lock.joined(me));
        }
    }
    for waiter in queue {
        let shorter: Vec<Waiter> = queue.iter().copied().filter(|w| w != waiter).collect();
        let removed = Lock::decode(word(lock.encode() & 0x7F, &shorter));
        assert_eq!(lock.left(waiter.thread), removed.promoted());
        check_promotion(removed, lock.left(waiter.thread));
    }
}
