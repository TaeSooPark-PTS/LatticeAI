use std::time::Duration;

use super::*;

fn amount(requests: u64, memory: u64, gpu: u64) -> Amount {
    Amount {
        requests,
        memory,
        gpu,
    }
}

fn quota(most: Amount, weight: u32) -> Quota {
    Quota { most, weight }
}

fn share(capacity: Amount, quotas: &[(&str, Quota)]) -> FairShare {
    let share = FairShare::new(capacity);
    let quotas = quotas.iter().map(|(name, quota)| ((*name).into(), *quota));
    share.enforce(Some(quotas.collect()));
    share
}

fn held(share: &FairShare, tenant: &str) -> Amount {
    let usage = share.usage();
    let found = usage.into_iter().find(|used| used.tenant == tenant);
    found.map(|used| used.held).unwrap_or_default()
}

async fn settle() {
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
}

type Log = Arc<Mutex<Vec<String>>>;

fn ask(share: &FairShare, tenant: &str, wants: Amount, log: &Log) -> tokio::task::JoinHandle<()> {
    let (share, tenant, log) = (share.clone(), tenant.to_owned(), Arc::clone(log));
    tokio::spawn(async move {
        let grant = share.acquire(&tenant, wants).await.unwrap();
        lock(&log).push(tenant);
        tokio::time::sleep(Duration::from_millis(10)).await;
        drop(grant);
    })
}

#[tokio::test]
async fn without_a_policy_nothing_waits() {
    let share = FairShare::new(amount(1, 1, 1));
    let mut grants = Vec::new();
    for _ in 0..50 {
        grants.push(share.acquire("a", amount(1, 9, 9)).await.unwrap());
    }
    assert_eq!(held(&share, "a").requests, 50);
    drop(grants);
    assert!(share.usage().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_flood_of_one_tenant_does_not_make_another_wait_for_it() {
    let share = share(amount(1, 0, 0), &[]);
    let log = Log::default();
    let mut work = Vec::new();
    for _ in 0..100 {
        work.push(ask(&share, "loud", Amount::ONE_REQUEST, &log));
    }
    settle().await;
    for _ in 0..3 {
        work.push(ask(&share, "quiet", Amount::ONE_REQUEST, &log));
    }
    for done in work {
        done.await.unwrap();
    }
    let order = lock(&log).clone();
    let last = order.iter().rposition(|tenant| tenant == "quiet").unwrap();
    assert!(last <= 7, "{order:?}");
    assert_eq!(order.len(), 103);
}

#[tokio::test(start_paused = true)]
async fn turns_follow_the_weights() {
    for places in [1, 4] {
        let most = OPEN.most;
        let share = share(
            amount(places, 0, 0),
            &[("three", quota(most, 3)), ("one", quota(most, 1))],
        );
        let log = Log::default();
        let mut work = Vec::new();
        for _ in 0..60 {
            work.push(ask(&share, "one", Amount::ONE_REQUEST, &log));
            work.push(ask(&share, "three", Amount::ONE_REQUEST, &log));
        }
        for done in work {
            done.await.unwrap();
        }
        let first = lock(&log)[4..44].to_vec();
        let three = first.iter().filter(|tenant| *tenant == "three").count();
        assert!((27..=33).contains(&three), "{places} places: {three} of 40");
    }
}

#[tokio::test(start_paused = true)]
async fn the_share_that_counts_is_the_largest_of_any_resource() {
    let share = share(amount(100, 9, 18), &[]);
    let log = Log::default();
    let mut work = Vec::new();
    for _ in 0..20 {
        work.push(ask(&share, "gpu", amount(1, 1, 4), &log));
        work.push(ask(&share, "memory", amount(1, 3, 1), &log));
    }
    settle().await;
    assert_eq!(held(&share, "gpu"), amount(3, 3, 12));
    assert_eq!(held(&share, "memory"), amount(2, 6, 2));
    for done in work {
        done.await.unwrap();
    }
}

#[tokio::test]
async fn a_tenant_at_its_limit_waits_without_holding_up_others() {
    let share = share(
        amount(10, 0, 0),
        &[("small", quota(amount(2, u64::MAX, u64::MAX), 1))],
    );
    let one = share.acquire("small", Amount::ONE_REQUEST).await.unwrap();
    let _two = share.acquire("small", Amount::ONE_REQUEST).await.unwrap();
    let third = share.acquire("small", Amount::ONE_REQUEST);
    tokio::pin!(third);
    let early = tokio::time::timeout(Duration::from_millis(20), third.as_mut()).await;
    assert!(early.is_err());
    let mut others = Vec::new();
    for _ in 0..8 {
        others.push(share.acquire("other", Amount::ONE_REQUEST).await.unwrap());
    }
    drop((one, others.pop()));
    assert_eq!(third.await.unwrap().tenant(), "small");
}

#[tokio::test]
async fn work_that_can_never_run_is_refused_at_once() {
    let share = share(amount(10, 100, 0), &[("small", quota(amount(2, 50, 0), 1))]);
    let refused = share.acquire("small", amount(1, 51, 0)).await.unwrap_err();
    assert!(refused.to_string().contains("51 bytes of memory"));
    let alone = share.acquire("other", amount(1, 1_000, 0)).await.unwrap();
    assert_eq!(held(&share, "other").memory, 100);
    drop(alone);
    let busy = share.acquire("other", amount(1, 100, 0)).await.unwrap();
    let waiting = {
        let share = share.clone();
        tokio::spawn(async move { share.acquire("small", amount(1, 50, 0)).await })
    };
    settle().await;
    let tighter = [("small".to_owned(), quota(amount(2, 10, 0), 1))];
    share.enforce(Some(tighter.into()));
    let why = waiting.await.unwrap().unwrap_err();
    assert!(matches!(why, Refusal::TooLarge { limit: 10, .. }));
    drop(busy);
}

#[tokio::test(start_paused = true)]
async fn a_large_request_is_not_passed_for_ever_by_small_ones() {
    let share = share(amount(8, 8, 0), &[]);
    let log = Log::default();
    let mut work = Vec::new();
    for _ in 0..80 {
        work.push(ask(&share, "small", amount(1, 1, 0), &log));
    }
    settle().await;
    work.push(ask(&share, "large", amount(1, 8, 0), &log));
    for done in work {
        done.await.unwrap();
    }
    let place = lock(&log).iter().position(|tenant| tenant == "large");
    assert!(place.unwrap() <= 16, "{place:?}");
}

#[tokio::test]
async fn a_caller_that_leaves_gives_its_place_back() {
    let share = share(amount(1, 0, 0), &[]);
    let busy = share.acquire("a", Amount::ONE_REQUEST).await.unwrap();
    {
        let left = share.acquire("b", Amount::ONE_REQUEST);
        tokio::pin!(left);
        let early = tokio::time::timeout(Duration::from_millis(5), left.as_mut()).await;
        assert!(early.is_err());
        assert_eq!(share.usage().len(), 2);
        drop(busy);
    }
    let next = tokio::time::timeout(
        Duration::from_secs(1),
        share.acquire("c", Amount::ONE_REQUEST),
    );
    drop(next.await.expect("the place was given back").unwrap());
    assert!(share.usage().is_empty());
}

#[tokio::test]
async fn a_line_has_an_end_and_ending_the_policy_lets_everybody_through() {
    let share = share(amount(1, 0, 0), &[]);
    let busy = share.acquire("a", Amount::ONE_REQUEST).await.unwrap();
    let mut work = Vec::new();
    for _ in 0..MOST_WAITING {
        let share = share.clone();
        work.push(tokio::spawn(async move {
            share.acquire("a", Amount::ONE_REQUEST).await
        }));
    }
    settle().await;
    let refused = share.acquire("a", Amount::ONE_REQUEST).await;
    assert_eq!(refused.unwrap_err(), Refusal::Busy);
    share.enforce(None);
    let mut grants = Vec::new();
    for asked in work {
        grants.push(asked.await.unwrap().unwrap());
    }
    drop((grants, busy));
    assert!(share.usage().is_empty());
}

#[tokio::test(start_paused = true)]
async fn everybody_is_served_and_no_limit_is_passed_whatever_arrives() {
    let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
    let mut roll = move |sides: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % sides
    };
    for _ in 0..40 {
        let capacity = amount(1 + roll(6), 10 + roll(90), roll(80));
        let names = ["a", "b", "c", "d"];
        let quotas: Vec<(&str, Quota)> = names
            .iter()
            .map(|name| {
                let most = amount(1 + roll(4), 20 + roll(80), 20 + roll(60));
                (*name, quota(most, 1 + roll(5) as u32))
            })
            .collect();
        let share = share(capacity, &quotas);
        let mut work = Vec::new();
        for _ in 0..120 {
            let (name, limit) = quotas[roll(4) as usize];
            let wants = amount(1, roll(21), roll(21));
            let (share, time, leaves) = (share.clone(), 1 + roll(30), roll(7) == 0);
            let start = roll(200);
            work.push(tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(start)).await;
                let asked = share.acquire(name, wants);
                let grant = if leaves {
                    match tokio::time::timeout(Duration::from_millis(time), asked).await {
                        Ok(grant) => grant.unwrap(),
                        Err(_) => return,
                    }
                } else {
                    asked.await.unwrap()
                };
                assert!(held(&share, name).fits(limit.most));
                let all = share.usage().into_iter().map(|used| used.held);
                let all = all.fold(Amount::default(), |sum, held| {
                    sum.each(held, u64::saturating_add)
                });
                assert!(all.fits(share.capacity()), "{all:?}");
                tokio::time::sleep(Duration::from_millis(time)).await;
                drop(grant);
            }));
        }
        for done in work {
            let served = tokio::time::timeout(Duration::from_secs(600), done).await;
            served.expect("nobody waits for ever").unwrap();
        }
        assert!(share.usage().is_empty());
    }
}
