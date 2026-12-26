//! Two and three devices over real sockets: sync, conflicts, cuts, keys and revocation.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use common::{paired, Answers, Device};
use lattice_egress::permit::PolicyChange;
use lattice_sync::identity::DeviceKey;
use lattice_sync::ledger::Conflict;
use lattice_sync::link::{Answer, Handler, Link, Message};
use lattice_sync::{exchange, jobs, pack, relay, Error, HardwareKey, Id};

const LIMIT: Duration = Duration::from_secs(5);

#[tokio::test]
async fn changes_and_deletions_reach_the_other_device() {
    let dir = tempfile::tempdir().unwrap();
    let one = Device::start(dir.path(), 1, true);
    let two = Device::start(dir.path(), 2, true);
    let space = paired(&one, &two).await;
    two.serve();
    one.graph.put("edge:a", "1", "relation");
    one.graph.put("a", "1", "from one");
    two.graph.put("b", "1", "from two");
    let report = one.round(&two, space).await.unwrap();
    assert_eq!((report.sent, report.received), (2, 1));
    assert_eq!(one.graph.values().len(), 3);
    assert_eq!(one.graph.values(), two.graph.values());
    let idle = one.round(&two, space).await.unwrap();
    assert_eq!((idle.sent, idle.received), (0, 0));
    two.graph.delete("b");
    two.graph.put("a", "2", "changed on two");
    one.round(&two, space).await.unwrap();
    assert_eq!(one.graph.values(), two.graph.values());
    assert_eq!(one.graph.values()["a"], "changed on two");
    assert!(!one.graph.values().contains_key("b"));
}

#[tokio::test]
async fn edits_at_the_same_time_become_branches_and_a_person_chooses() {
    let dir = tempfile::tempdir().unwrap();
    let one = Device::start(dir.path(), 1, true);
    let two = Device::start(dir.path(), 2, true);
    let space = paired(&one, &two).await;
    two.serve();
    one.graph.put("a", "1", "start");
    one.round(&two, space).await.unwrap();
    one.graph.put("a", "2", "one was here");
    two.graph.put("a", "3", "two was here");
    one.round(&two, space).await.unwrap();
    assert_eq!(one.graph.values(), two.graph.values());
    assert_eq!(one.graph.values()["a"], "two was here");
    for device in [&one, &two] {
        let conflicts = device.ledger.conflicts(space).unwrap();
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].name, "a");
        let contents: Vec<_> = conflicts[0]
            .branches
            .iter()
            .filter_map(Conflict::content)
            .collect();
        assert!(contents.contains(&b"one was here".as_slice()));
        assert!(contents.contains(&b"two was here".as_slice()));
    }
    let conflict = one.ledger.conflicts(space).unwrap().remove(0);
    let chosen = conflict
        .branches
        .iter()
        .find(|branch| Conflict::content(branch) == Some(b"one was here"))
        .unwrap();
    one.ledger
        .resolve(space, conflict.document, chosen.digest(), "4")
        .unwrap();
    one.round(&two, space).await.unwrap();
    assert_eq!(two.graph.values()["a"], "one was here");
    assert_eq!(one.graph.values(), two.graph.values());
    assert!(two.ledger.conflicts(space).unwrap().is_empty());
}

#[tokio::test]
async fn a_change_during_projection_is_not_written_over() {
    let dir = tempfile::tempdir().unwrap();
    let one = Device::start(dir.path(), 1, true);
    let two = Device::start(dir.path(), 2, true);
    let space = paired(&one, &two).await;
    two.serve();
    one.graph.put("a", "1", "start");
    one.round(&two, space).await.unwrap();
    two.graph.put("a", "2", "remote");
    two.capture(space);
    let link = one.door.dial(two.address(), two.id()).await.unwrap();
    exchange::round(&one.ledger, &link, "one").await.unwrap();
    one.graph.put("a", "3", "typed just now");
    let projected = one.ledger.project(space, &one.graph).unwrap();
    assert_eq!((projected.applied, projected.waiting), (0, 1));
    assert_eq!(one.graph.values()["a"], "typed just now");
    one.round(&two, space).await.unwrap();
    assert_eq!(one.ledger.conflicts(space).unwrap().len(), 1);
    assert_eq!(one.graph.values(), two.graph.values());
}

/// Answers so many calls and then breaks the connection.
struct Breaking {
    answers: Answers,
    left: AtomicUsize,
}

impl Handler for Breaking {
    fn answer<'a>(&'a self, link: &'a Link, message: Message) -> Answer<'a> {
        if self
            .left
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_err()
        {
            link.close();
        }
        self.answers.answer(link, message)
    }
}

#[tokio::test]
async fn devices_converge_after_a_cut_at_any_call() {
    let dir = tempfile::tempdir().unwrap();
    let one = Device::start(dir.path(), 1, true);
    let two = Device::start(dir.path(), 2, true);
    let space = paired(&one, &two).await;
    let mut whole = 0;
    for cut in 0..12 {
        for index in 0..600 {
            let name = format!("one-{index}");
            one.graph.put(&name, "1", &format!("{cut}"));
        }
        for index in 0..600 {
            let name = format!("two-{index}");
            two.graph.put(&name, "1", &format!("{cut}"));
        }
        one.capture(space);
        two.capture(space);
        let breaking = Breaking {
            answers: Answers(Arc::clone(&two.ledger)),
            left: AtomicUsize::new(cut),
        };
        let (link, back) = tokio::join!(one.door.dial(two.address(), two.id()), async {
            two.door.knock().await.unwrap().admit().await
        });
        let (link, back) = (link.unwrap(), back.unwrap());
        let (done, _) = tokio::join!(
            async {
                let done = exchange::round(&one.ledger, &link, "one").await;
                link.close();
                done
            },
            back.serve(&breaking)
        );
        assert!(cut > 4 || done.is_err(), "cut {cut}");
        whole += usize::from(done.is_ok());
        one.project(space);
        two.project(space);
    }
    assert!(whole > 0);
    two.serve();
    one.round(&two, space).await.unwrap();
    assert_eq!(one.graph.values().len(), 1200);
    assert_eq!(one.graph.values(), two.graph.values());
    assert!(one.ledger.conflicts(space).unwrap().is_empty());
}

#[tokio::test]
async fn a_stranger_and_a_revoked_device_get_no_connection() {
    let dir = tempfile::tempdir().unwrap();
    let one = Device::start(dir.path(), 1, true);
    let two = Device::start(dir.path(), 2, true);
    let space = paired(&one, &two).await;
    let closed = Device::start(dir.path(), 3, false);
    closed.serve();
    let refused = |link: Result<Link, Error>| async {
        let Ok(link) = link else { return };
        let asked = link
            .call(&Message::new("hello", serde_json::Value::Null))
            .await;
        assert_eq!(asked, Err(Error::Unreachable));
    };
    refused(one.door.dial(closed.address(), closed.id()).await).await;
    let wrong = one.door.dial(two.address(), [9; 32]).await;
    assert_eq!(wrong.map(|_| ()), Err(Error::Unreachable));
    two.serve();
    let link = one.door.dial(two.address(), two.id()).await.unwrap();
    exchange::round(&one.ledger, &link, "one").await.unwrap();
    let old = two.ledger.space_key(space).unwrap();
    two.ledger.revoke(one.id()).unwrap();
    assert_ne!(two.ledger.space_key(space).unwrap(), old);
    let after = exchange::round(&one.ledger, &link, "one").await;
    assert_eq!(after, Err(Error::Denied));
    let again = common::Device {
        door: Arc::clone(&two.door),
        ledger: Arc::clone(&two.ledger),
        graph: common::Graph::default(),
        proxy: Arc::clone(&two.proxy),
    };
    let peers = again.ledger.peers().unwrap();
    assert!(peers.is_revoked(one.id()));
    assert_eq!(peers.authorize(one.id()), Err(Error::Denied));
    let offered = two.ledger.offer(one.id(), [1; 32], "x", 1, &[2; 32]);
    assert_eq!(offered, Err(Error::Denied));
}

#[tokio::test]
async fn an_offer_waits_for_a_person_and_a_new_key_reaches_the_members() {
    let dir = tempfile::tempdir().unwrap();
    let one = Device::start(dir.path(), 1, true);
    let two = Device::start(dir.path(), 2, true);
    let first = paired(&one, &two).await;
    two.serve();
    let second = one.ledger.create_space("team", "a@x", "Team").unwrap().id;
    one.ledger.share(second, two.id()).unwrap();
    one.round(&two, first).await.unwrap();
    let offers = two.ledger.offers().unwrap();
    assert_eq!(offers.len(), 1);
    assert_eq!((offers[0].space, offers[0].name.as_str()), (second, "Team"));
    exchange::decline(&two.ledger, second).unwrap();
    one.round(&two, first).await.unwrap();
    assert!(two.ledger.offers().unwrap().is_empty());
    one.graph.put("a", "1", "before");
    one.round(&two, first).await.unwrap();
    let three = DeviceKey::from_secret(&[3; 32]).public();
    one.ledger.unshare(first, three).unwrap();
    assert!(one.ledger.key_state(first).unwrap() > two.ledger.key_state(first).unwrap());
    one.graph.put("a", "2", "after");
    one.round(&two, first).await.unwrap();
    assert_eq!(
        one.ledger.space_key(first).unwrap(),
        two.ledger.space_key(first).unwrap()
    );
    assert_eq!(two.graph.values()["a"], "after");
    two.ledger.unshare(first, three).unwrap();
    two.graph.put("a", "3", "back");
    one.round(&two, first).await.unwrap();
    assert_eq!(one.graph.values()["a"], "back");
}

#[tokio::test]
async fn a_withdrawn_permission_ends_the_connection_and_the_door() {
    let dir = tempfile::tempdir().unwrap();
    let one = Device::start(dir.path(), 1, true);
    let two = Device::start(dir.path(), 2, true);
    let space = paired(&one, &two).await;
    two.serve();
    let link = one.door.dial(two.address(), two.id()).await.unwrap();
    exchange::round(&one.ledger, &link, "one").await.unwrap();
    one.proxy.apply(PolicyChange::Epoch(2)).await.unwrap();
    assert!(one.door.is_closed());
    let after = tokio::time::timeout(LIMIT, exchange::round(&one.ledger, &link, "one")).await;
    assert_eq!(after, Ok(Err(Error::Unreachable)));
    let ended = tokio::time::timeout(LIMIT, one.door.knock()).await;
    assert!(ended.is_ok_and(|knock| knock.is_none()));
    assert!(one.round(&two, space).await.is_err());
}

struct Worker {
    key: DeviceKey,
    forge: bool,
}

impl Handler for Worker {
    fn answer<'a>(&'a self, _: &'a Link, message: Message) -> Answer<'a> {
        Box::pin(async move {
            let (_, kind) = jobs::asked(&message)?;
            assert_eq!(kind, "embedding");
            let output = [message.body(), b" done"].concat();
            let mut answer = jobs::answer(&self.key, &message, output)?;
            if self.forge {
                answer.parts[1].push(1);
            }
            Ok(answer)
        })
    }
}

#[tokio::test]
async fn a_result_counts_only_with_a_genuine_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let one = Device::start(dir.path(), 1, true);
    let two = Device::start(dir.path(), 2, true);
    paired(&one, &two).await;
    for forge in [false, true] {
        let (link, back) = tokio::join!(one.door.dial(two.address(), two.id()), async {
            two.door.knock().await.unwrap().admit().await
        });
        let (link, back) = (link.unwrap(), back.unwrap());
        let worker = Worker {
            key: two.ledger.key().clone(),
            forge,
        };
        let mut peers = one.ledger.peers().unwrap();
        let (result, _) = tokio::join!(
            async {
                let result = jobs::delegate(&link, &peers, "embedding", b"work", LIMIT).await;
                link.close();
                result
            },
            back.serve(&worker)
        );
        if forge {
            assert_eq!(result, Err(Error::Invalid));
            peers.revoke(two.id());
            let refused = jobs::delegate(&link, &peers, "embedding", b"work", LIMIT).await;
            assert_eq!(refused, Err(Error::Denied));
        } else {
            let (output, receipt) = result.unwrap();
            assert_eq!(output, b"work done");
            assert_eq!(receipt.check(&peers), Ok(()));
        }
    }
}

/// Reads both sides of a relayed connection like a relay that was taken over.
async fn curious_relay(seen: Arc<std::sync::Mutex<Vec<u8>>>) -> std::net::SocketAddr {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let mut ends = Vec::new();
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut header = [0; 192];
            stream.read_exact(&mut header).await.unwrap();
            ends.push(stream.into_split());
        }
        let (two, one) = (ends.pop().unwrap(), ends.pop().unwrap());
        for (mut from, mut to) in [(one.0, two.1), (two.0, one.1)] {
            let seen = Arc::clone(&seen);
            tokio::spawn(async move {
                let mut frame = vec![0; relay::FRAME];
                while from.read_exact(&mut frame).await.is_ok() {
                    seen.lock().unwrap().extend(&frame);
                    if to.write_all(&frame).await.is_err() {
                        break;
                    }
                }
            });
        }
    });
    address
}

#[tokio::test]
async fn a_relay_sees_only_sealed_frames_of_one_size() {
    let dir = tempfile::tempdir().unwrap();
    let one = Device::start(dir.path(), 1, true);
    let two = Device::start(dir.path(), 2, true);
    let space = paired(&one, &two).await;
    one.graph.put("secret-title", "1", "secret-content");
    two.graph.put("other-title", "1", "other-content");
    one.capture(space);
    two.capture(space);
    let seen = Arc::default();
    let address = curious_relay(Arc::clone(&seen)).await;
    let room = relay::Room {
        session: [3; 32],
        token: [4; 32],
    };
    let connect = || async { tokio::net::TcpStream::connect(address).await.unwrap() };
    let (ours, theirs) = (connect().await, connect().await);
    let (link, back) = tokio::join!(
        relay::join(ours, one.ledger.key(), two.id(), &room),
        relay::join(theirs, two.ledger.key(), one.id(), &room)
    );
    let (link, back) = (link.unwrap(), back.unwrap());
    let (caller, answering, link, back) = if relay::calls(one.id(), two.id()) {
        (&one, &two, link, back)
    } else {
        (&two, &one, back, link)
    };
    let answers = Answers(Arc::clone(&answering.ledger));
    let report = tokio::select! {
        report = exchange::round(&caller.ledger, &link, "caller") => report.unwrap(),
        ended = back.serve(&answers) => panic!("{ended:?}"),
    };
    assert_eq!(report.sent + report.received, 2);
    one.project(space);
    two.project(space);
    assert_eq!(one.graph.values().len(), 2);
    assert_eq!(one.graph.values(), two.graph.values());
    let seen = seen.lock().unwrap();
    assert!(!seen.is_empty() && seen.len() % relay::FRAME == 0);
    for text in ["secret", "title", "content", "hello", "Home", "caller"] {
        let found = seen.windows(text.len()).any(|part| part == text.as_bytes());
        assert!(!found, "{text}");
    }
}

#[tokio::test]
async fn a_relay_that_puts_another_device_in_between_is_noticed() {
    let (one, two) = (
        DeviceKey::from_secret(&[1; 32]),
        DeviceKey::from_secret(&[2; 32]),
    );
    let waits = relay::calls(one.public(), two.public());
    let other = (3..=255)
        .map(|seed| DeviceKey::from_secret(&[seed; 32]))
        .find(|other| relay::calls(one.public(), other.public()) == waits)
        .unwrap();
    let address = curious_relay(Arc::default()).await;
    let room = relay::Room {
        session: [3; 32],
        token: [4; 32],
    };
    let connect = || async { tokio::net::TcpStream::connect(address).await.unwrap() };
    let (ours, theirs) = (connect().await, connect().await);
    let (first, second) = tokio::join!(
        relay::join(ours, &one, two.public(), &room),
        relay::join(theirs, &other, one.public(), &room)
    );
    assert!(first.is_err() || second.is_err());
}

#[tokio::test]
async fn a_pack_carries_edits_without_a_network() {
    let dir = tempfile::tempdir().unwrap();
    let one = Device::start(dir.path(), 1, true);
    let two = Device::start(dir.path(), 2, true);
    let space: Id = paired(&one, &two).await;
    one.graph.put("a", "1", "offline");
    one.capture(space);
    let key = one.ledger.space_key(space).unwrap();
    let edits = one.ledger.edits_after(space, 0).unwrap();
    let delta = pack::Delta {
        space,
        edits: edits.0,
    };
    let bytes = pack::export(&delta, &key, one.ledger.key()).unwrap();
    assert_eq!(two.ledger.import_pack(&bytes).unwrap().changed, 1);
    assert_eq!(two.ledger.import_pack(&bytes), Err(Error::Replay));
    two.project(space);
    assert_eq!(two.graph.values()["a"], "offline");
    two.ledger.revoke(one.id()).unwrap();
    assert_eq!(two.ledger.import_pack(&bytes), Err(Error::Denied));
}
