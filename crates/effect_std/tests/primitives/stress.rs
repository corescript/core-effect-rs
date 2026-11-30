//! Many fibers contend on each primitive across worker threads while others are interrupted
//! mid-wait; nothing may be lost, duplicated, or left behind.

use std::collections::BTreeSet;
use std::convert::Infallible;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use effect_std::{
    Concurrency, Deferred, Dequeue, Effect, Enqueue, Fiber, Latch, PartitionedSemaphore, PubSub,
    Queue, Ref, RunError, Semaphore, Subscription, SynchronizedRef,
};

use crate::support::{Log, PATIENCE, Plain, entries, joined, lock, now, record};

/// A deterministic pseudo-random sequence, so every run exercises the same mix.
struct Lcg(u64);

impl Lcg {
    fn below(&mut self, bound: usize) -> usize {
        self.0 =
            self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(self.0 >> 33).unwrap_or(0) % bound
    }
}

/// The items as a set, failing the test if any appears twice.
fn distinct(items: &[u64]) -> BTreeSet<u64> {
    let set: BTreeSet<u64> = items.iter().copied().collect();
    assert_eq!(set.len(), items.len(), "an item was delivered twice");
    set
}

/// Joins every fiber, each of which either succeeded or was interrupted.
async fn join_all<A: Send + 'static>(fibers: Vec<Fiber<A, Infallible>>) -> Vec<Option<A>> {
    let mut results = Vec::with_capacity(fibers.len());
    for fiber in fibers {
        results.push(match joined(fiber).await {
            Ok(value) => Some(value),
            Err(RunError::Interrupted) => None,
            Err(other) => panic!("a fiber failed: {other}"),
        });
    }
    results
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_ref_updates_never_lose_an_increment() {
    let counter = Ref::make_unsafe(0_u64);
    let workers = (0..16).map(|_| {
        Effect::for_each(0..500, |_| counter.update(|n| n + 1), Concurrency::Sequential).as_void()
    });
    let all: Plain<Vec<()>> = Effect::all(workers, Concurrency::Unbounded);

    assert!(all.run().await.is_ok());
    assert_eq!(now(counter.get::<(), _>()), 8_000);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn synchronized_updates_never_overlap_under_contention() {
    let cell = SynchronizedRef::make_unsafe(0_u64);
    let (inside, overlaps) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicUsize::new(0)));
    let (entering, leaving, counted) = (Arc::clone(&inside), inside, Arc::clone(&overlaps));
    let update: Plain<()> = cell.update_effect(move |n| {
        let (entering, leaving, counted) =
            (Arc::clone(&entering), Arc::clone(&leaving), Arc::clone(&counted));
        Effect::sync(move || {
            if entering.swap(true, Ordering::SeqCst) {
                counted.fetch_add(1, Ordering::SeqCst);
            }
        })
        .zip_right(Effect::yield_now())
        .zip_right(Effect::sync(move || leaving.store(false, Ordering::SeqCst)))
        .as_value(n + 1)
    });
    let workers = (0..8)
        .map(|_| Effect::for_each(0..100, |_| update.clone(), Concurrency::Sequential).as_void());
    let all: Plain<Vec<()>> = Effect::all(workers, Concurrency::Unbounded);

    assert!(all.run().await.is_ok());
    assert_eq!(overlaps.load(Ordering::SeqCst), 0);
    assert_eq!(now(cell.get::<(), _>()), 800);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_deferred_completes_once_for_racing_completers_and_waiters() {
    let deferred = Deferred::<u64>::make_unsafe();
    let mut rng = Lcg(11);
    let waiters: Vec<_> = (0..32).map(|_| deferred.await_().run_fork()).collect();
    for waiter in &waiters {
        if rng.below(3) == 0 {
            waiter.interrupt_handle().interrupt_now();
        }
    }
    let completers: Vec<_> =
        (0..8).map(|n| deferred.succeed::<Infallible, _>(n).run_fork()).collect();

    let wins = join_all(completers).await.into_iter().filter(|won| *won == Some(true)).count();
    assert_eq!(wins, 1);
    let value = now(deferred.await_());
    for received in join_all(waiters).await.into_iter().flatten() {
        assert_eq!(received, value);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_latch_lets_every_waiter_through_despite_interruptions_and_releases() {
    let latch = Latch::make_unsafe(false);
    let passed = Arc::new(AtomicUsize::new(0));
    let mut rng = Lcg(5);
    let mut waiters = Vec::new();
    for round in 0..64 {
        let counted = Arc::clone(&passed);
        let waiter: Plain<()> = latch.when_open(Effect::sync(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        }));
        let waiter = waiter.run_fork();
        if rng.below(3) == 0 {
            waiter.interrupt_handle().interrupt_now();
        }
        if round % 16 == 15 {
            assert!(now(latch.release::<(), _>()));
        }
        waiters.push(waiter);
        tokio::task::yield_now().await;
    }
    let opener: Plain<bool> = latch.open();
    assert_eq!(joined(opener.run_fork()).await.ok(), Some(true));

    let through = join_all(waiters).await.into_iter().flatten().count();
    assert_eq!(passed.load(Ordering::SeqCst), through);
}

/// An effect that counts `permits` in use while it runs and records the most ever in use.
fn occupy(permits: usize, in_use: &Arc<AtomicUsize>, peak: &Arc<AtomicUsize>) -> Plain<()> {
    let (in_use, peak) = (Arc::clone(in_use), Arc::clone(peak));
    Effect::uninterruptible_mask(move |restore| {
        let (entering, leaving, peak) =
            (Arc::clone(&in_use), Arc::clone(&in_use), Arc::clone(&peak));
        let enter = Effect::sync(move || {
            let held = entering.fetch_add(permits, Ordering::SeqCst) + permits;
            peak.fetch_max(held, Ordering::SeqCst);
        });
        let leave = Effect::sync(move || {
            leaving.fetch_sub(permits, Ordering::SeqCst);
        });
        enter.zip_right(restore.apply(Effect::yield_now()).ensuring(leave))
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_semaphore_never_overcommits_or_leaks_permits_under_interruption() {
    let semaphore = Semaphore::make_unsafe(4);
    let (in_use, peak) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let mut rng = Lcg(3);
    let mut fibers = Vec::new();
    for _ in 0..96 {
        let permits = rng.below(3) + 1;
        let fiber = semaphore.with_permits(permits, occupy(permits, &in_use, &peak)).run_fork();
        if rng.below(3) == 0 {
            fiber.interrupt_handle().interrupt_now();
        }
        fibers.push(fiber);
    }
    join_all(fibers).await;

    assert!(peak.load(Ordering::SeqCst) <= 4);
    assert_eq!(in_use.load(Ordering::SeqCst), 0);
    assert!(now(semaphore.with_permits_if_available::<_, (), _>(4, Effect::unit())).is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_partitioned_semaphore_never_overcommits_or_leaks_permits_under_interruption() {
    let partitioned: PartitionedSemaphore<usize> = now(Semaphore::make_partitioned::<_, (), _>(3));
    let (in_use, peak) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let mut rng = Lcg(17);
    let mut fibers = Vec::new();
    for _ in 0..96 {
        let (key, permits) = (rng.below(4), rng.below(2) + 1);
        let guarded = partitioned.with_permits(key, permits, occupy(permits, &in_use, &peak));
        let fiber = guarded.run_fork();
        if rng.below(3) == 0 {
            fiber.interrupt_handle().interrupt_now();
        }
        fibers.push(fiber);
    }
    join_all(fibers).await;

    assert!(peak.load(Ordering::SeqCst) <= 3);
    assert_eq!(in_use.load(Ordering::SeqCst), 0);
    assert!(now(partitioned.with_permits(9, 3, Effect::<bool, ()>::succeed(true))));
}

/// Takes one item and records it, even if the fiber is interrupted as the item arrives;
/// succeeds with `false` once the queue is done.
fn take_and_record(queue: &Queue<u64>, received: &Log<u64>) -> Plain<bool> {
    let (queue, received) = (queue.clone(), received.clone());
    Effect::uninterruptible_mask(move |restore| {
        let received = received.clone();
        restore.apply(queue.take()).either().flat_map(move |taken| match taken {
            Ok(item) => record(&received, item).as_value(true),
            Err(_) => Effect::succeed(false),
        })
    })
}

/// Offers one item and records it if the queue accepted it.
fn offer_and_record(queue: &Queue<u64>, item: u64, confirmed: &Log<u64>) -> Plain<bool> {
    let (queue, confirmed) = (queue.clone(), confirmed.clone());
    Effect::uninterruptible_mask(move |restore| {
        let confirmed = confirmed.clone();
        restore.apply(queue.offer(item)).flat_map(move |accepted| {
            let recorded = if accepted { record(&confirmed, item) } else { Effect::unit() };
            recorded.as_value(accepted)
        })
    })
}

fn produce(queue: &Queue<u64>, items: Range<u64>, confirmed: &Log<u64>) -> Plain<()> {
    let (queue, confirmed) = (queue.clone(), confirmed.clone());
    Effect::generator(move |y| {
        let (queue, confirmed, items) = (queue.clone(), confirmed.clone(), items.clone());
        async move {
            for item in items {
                y.run(offer_and_record(&queue, item, &confirmed)).await;
            }
            Ok(())
        }
    })
}

fn consume(queue: &Queue<u64>, received: &Log<u64>) -> Plain<()> {
    let step = take_and_record(queue, received);
    Effect::generator(move |y| {
        let step = step.clone();
        async move {
            while y.run(step.clone()).await {}
            Ok(())
        }
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_queue_conserves_items_under_contention_and_interruption() {
    const PRODUCERS: u64 = 8;
    const ITEMS: u64 = 300;
    let queue: Queue<u64> = now(Queue::bounded::<(), _>(4));
    let (confirmed, received) = (Log::<u64>::default(), Log::<u64>::default());
    let producers: Vec<_> = (0..PRODUCERS)
        .map(|p| produce(&queue, p * ITEMS..(p + 1) * ITEMS, &confirmed).run_fork())
        .collect();
    let consumers: Vec<_> = (0..6).map(|_| consume(&queue, &received).run_fork()).collect();

    let mut rng = Lcg(23);
    let mut chaos = Vec::new();
    for round in 0..300 {
        let fiber = if round % 2 == 0 {
            take_and_record(&queue, &received).run_fork()
        } else {
            offer_and_record(&queue, PRODUCERS * ITEMS + round, &confirmed).run_fork()
        };
        if rng.below(4) != 0 {
            fiber.interrupt_handle().interrupt_now();
        }
        if round == 100 {
            producers[0].interrupt_handle().interrupt_now();
            consumers[0].interrupt_handle().interrupt_now();
        }
        chaos.push(fiber);
        tokio::task::yield_now().await;
    }
    join_all(producers).await;
    assert!(queue.end_unsafe());
    join_all(consumers).await;
    join_all(chaos).await;

    let mut delivered = entries(&received);
    delivered.extend(now(queue.clear::<(), _>()));
    let delivered = distinct(&delivered);
    assert!(distinct(&entries(&confirmed)).is_subset(&delivered), "an accepted item was lost");
    assert!((ITEMS..PRODUCERS * ITEMS).all(|item| delivered.contains(&item)));
    assert!(delivered.iter().all(|item| *item < PRODUCERS * ITEMS + 300));
}

/// Takes from `subscription` until interrupted, recording every message in order.
fn subscriber(subscription: &Subscription<u64>, log: &Log<u64>) -> Plain<()> {
    let (subscription, log) = (subscription.clone(), log.clone());
    let step: Plain<bool> = Effect::uninterruptible_mask(move |restore| {
        let log = log.clone();
        restore
            .apply(subscription.take())
            .flat_map(move |message| record(&log, message).as_value(true))
    });
    Effect::generator(move |y| {
        let step = step.clone();
        async move {
            while y.run(step.clone()).await {}
            Ok(())
        }
    })
}

/// Publishes one message and records it if it was published.
fn publish_and_record(pubsub: &PubSub<u64>, message: u64, published: &Log<u64>) -> Plain<()> {
    let (pubsub, published) = (pubsub.clone(), published.clone());
    Effect::uninterruptible_mask(move |restore| {
        let published = published.clone();
        restore
            .apply(pubsub.publish(message))
            .flat_map(move |ok| if ok { record(&published, message) } else { Effect::unit() })
    })
}

fn publisher(pubsub: &PubSub<u64>, messages: Range<u64>, published: &Log<u64>) -> Plain<()> {
    let (pubsub, published) = (pubsub.clone(), published.clone());
    Effect::generator(move |y| {
        let (pubsub, published, messages) = (pubsub.clone(), published.clone(), messages.clone());
        async move {
            for message in messages {
                y.run(publish_and_record(&pubsub, message, &published)).await;
            }
            Ok(())
        }
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pubsub_delivers_every_message_once_in_order_despite_interruptions() {
    const MESSAGES: u64 = 250;
    let pubsub: PubSub<u64> = now(PubSub::bounded::<(), _>(4));
    let subscriptions: Vec<Subscription<u64>> =
        (0..4).map(|_| now(pubsub.subscribe::<(), _>())).collect();
    let logs: Vec<Log<u64>> = subscriptions.iter().map(|_| Log::default()).collect();
    let published = Log::<u64>::default();
    let mut consumers: Vec<_> = subscriptions
        .iter()
        .zip(&logs)
        .map(|(subscription, log)| subscriber(subscription, log).run_fork())
        .collect();
    let publishers: Vec<_> = (0..4)
        .map(|p| publisher(&pubsub, p * MESSAGES..(p + 1) * MESSAGES, &published).run_fork())
        .collect();

    let mut rng = Lcg(31);
    for round in 0..60 {
        let index = rng.below(4);
        let previous = consumers.remove(index);
        previous.interrupt_handle().interrupt_now();
        join_all(vec![previous]).await;
        consumers.insert(index, subscriber(&subscriptions[index], &logs[index]).run_fork());
        if round == 20 {
            publishers[0].interrupt_handle().interrupt_now();
        }
        tokio::task::yield_now().await;
    }
    join_all(publishers).await;
    let total = entries(&published).len();
    let caught_up = tokio::time::timeout(PATIENCE, async {
        while logs.iter().any(|log| lock(log).len() < total) {
            tokio::task::yield_now().await;
        }
    });
    assert!(caught_up.await.is_ok(), "a subscriber never received every message");
    now(pubsub.shutdown::<(), _>());
    join_all(consumers).await;

    let expected = distinct(&entries(&published));
    assert!((MESSAGES..4 * MESSAGES).all(|message| expected.contains(&message)));
    let first = entries(&logs[0]);
    for log in &logs {
        let received = entries(log);
        assert_eq!(distinct(&received), expected);
        assert_eq!(received, first, "subscribers saw different orders");
    }
}
