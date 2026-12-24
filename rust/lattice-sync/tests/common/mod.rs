use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};

use lattice_egress::credentials::Vault;
use lattice_egress::permit::PermitDesk;
use lattice_egress::proxy::{ChainJournal, OutboundProxy, PairedSocket};
use lattice_sync::exchange;
use lattice_sync::identity::DeviceKey;
use lattice_sync::ledger::{Fate, Ledger, LocalDocument, Outcome, Projection, Target};
use lattice_sync::link::{Answer, Door, Handler, Link, Message};
use lattice_sync::pairing::Pairing;
use lattice_sync::{Error, Id, Result};

/// A graph in memory that behaves like the real one: it only changes what it was told to expect.
#[derive(Default)]
pub struct Graph {
    pub documents: Mutex<BTreeMap<String, (String, Vec<u8>)>>,
    pub hidden: Mutex<Vec<String>>,
}

impl Graph {
    pub fn put(&self, name: &str, stamp: &str, value: &str) {
        let entry = (stamp.to_owned(), value.as_bytes().to_vec());
        self.documents.lock().unwrap().insert(name.into(), entry);
    }

    pub fn delete(&self, name: &str) {
        self.documents.lock().unwrap().remove(name);
    }

    pub fn values(&self) -> BTreeMap<String, String> {
        let documents = self.documents.lock().unwrap();
        documents
            .iter()
            .map(|(name, (_, value))| (name.clone(), String::from_utf8(value.clone()).unwrap()))
            .collect()
    }
}

impl Projection for Graph {
    fn scan(&self, each: &mut dyn FnMut(LocalDocument) -> Result<()>) -> Result<()> {
        let hidden = self.hidden.lock().unwrap().clone();
        for (name, (stamp, value)) in self.documents.lock().unwrap().iter() {
            if !hidden.contains(name) {
                each(LocalDocument {
                    name: name.clone(),
                    stamp: stamp.clone(),
                    value: value.clone(),
                })?;
            }
        }
        Ok(())
    }

    fn fate(&self, name: &str) -> Result<Fate> {
        let here = self.documents.lock().unwrap().contains_key(name);
        Ok(if here { Fate::Kept } else { Fate::Withdrawn })
    }

    fn apply(&self, targets: &[Target<'_>]) -> Result<Vec<Outcome>> {
        let mut documents = self.documents.lock().unwrap();
        let apply = |target: &Target<'_>| {
            let here = documents
                .get(target.name)
                .map(|(_, value)| Ledger::content_digest(target.name, value));
            if here != target.expected {
                return Outcome::Changed;
            }
            if target.value.is_empty() {
                documents.remove(target.name);
            } else if let Some(end) = target.name.strip_prefix("edge:") {
                if !documents.contains_key(end) {
                    return Outcome::Blocked("an end is missing".into());
                }
                documents.insert(
                    target.name.into(),
                    (target.stamp.into(), target.value.into()),
                );
            } else {
                documents.insert(
                    target.name.into(),
                    (target.stamp.into(), target.value.into()),
                );
            }
            Outcome::Done
        };
        Ok(targets.iter().map(apply).collect())
    }
}

pub fn proxy() -> (Arc<OutboundProxy>, Arc<ChainJournal>) {
    let journal = Arc::new(ChainJournal::default());
    let desk = Arc::new(PermitDesk::new(1).unwrap());
    let kept: Arc<ChainJournal> = Arc::clone(&journal);
    let proxy = OutboundProxy::direct(desk, Arc::new(Vault::default()), kept);
    (Arc::new(proxy), journal)
}

pub struct Device {
    pub ledger: Arc<Ledger>,
    pub door: Arc<Door>,
    pub graph: Graph,
    pub proxy: Arc<OutboundProxy>,
}

pub struct Answers(pub Arc<Ledger>);

impl Handler for Answers {
    fn answer<'a>(&'a self, link: &'a Link, message: Message) -> Answer<'a> {
        let (ledger, peer) = (Arc::clone(&self.0), link.peer());
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                exchange::answer(&ledger, peer, "device", &message).ok_or(Error::Invalid)?
            })
            .await
            .map_err(|_| Error::Storage)?
        })
    }
}

impl Device {
    /// A device that lets in whoever its ledger trusts, and everybody while `pairing` is set.
    pub fn start(folder: &Path, seed: u8, pairing: bool) -> Self {
        let key = DeviceKey::from_secret(&[seed; 32]);
        let path = folder.join(format!("ledger-{seed}.sqlite"));
        let ledger = Arc::new(Ledger::open(&path, key.clone()).unwrap());
        let (proxy, _) = proxy();
        let bind = SocketAddr::from(([127, 0, 0, 1], 0));
        let socket = PairedSocket::open_on(bind, Arc::clone(&proxy)).unwrap();
        let known = Arc::clone(&ledger);
        let gate = move |id| pairing || known.peers().is_ok_and(|p| p.authorize(id).is_ok());
        Self {
            door: Arc::new(Door::open(socket, key, Arc::new(gate)).unwrap()),
            ledger,
            graph: Graph::default(),
            proxy,
        }
    }

    pub fn id(&self) -> Id {
        self.ledger.device()
    }

    pub fn address(&self) -> SocketAddr {
        self.door.local_addr().unwrap()
    }

    /// Answers every device that gets in, until the test ends.
    pub fn serve(&self) {
        let (door, ledger) = (Arc::clone(&self.door), Arc::clone(&self.ledger));
        tokio::spawn(async move {
            while let Some(knock) = door.knock().await {
                let answers = Answers(Arc::clone(&ledger));
                tokio::spawn(async move {
                    if let Ok(link) = knock.admit().await {
                        let _ = link.serve(&answers).await;
                    }
                });
            }
        });
    }

    pub fn capture(&self, space: Id) {
        self.ledger.capture(space, &self.graph, "9999").unwrap();
    }

    pub fn project(&self, space: Id) {
        self.ledger.project(space, &self.graph).unwrap();
    }

    pub async fn round(&self, other: &Self, space: Id) -> Result<exchange::Report> {
        self.capture(space);
        other.capture(space);
        let link = self.door.dial(other.address(), other.id()).await?;
        let report = exchange::round(&self.ledger, &link, "device").await?;
        link.close();
        self.project(space);
        other.project(space);
        Ok(report)
    }
}

/// Makes two devices trust each other over a real connection, and gives them one workspace.
pub async fn paired(one: &Device, two: &Device) -> Id {
    let (link, back) = tokio::join!(one.door.dial(two.address(), two.id()), async {
        two.door.knock().await.unwrap().admit().await
    });
    let (link, back) = (link.unwrap(), back.unwrap());
    let here = Pairing::start(one.id(), &link).unwrap();
    let there = Pairing::start(two.id(), &back).unwrap();
    assert_eq!(here.sas(), there.sas());
    trust(one, &here, &there.proof(two.ledger.key()).unwrap(), two);
    trust(two, &there, &here.proof(one.ledger.key()).unwrap(), one);
    let space = one.ledger.create_space("personal", "a@x", "Home").unwrap();
    one.ledger.share(space.id, two.id()).unwrap();
    let name = space.name.as_str();
    let key = one.ledger.space_key(space.id).unwrap();
    two.ledger.offer(one.id(), space.id, name, 1, &key).unwrap();
    two.ledger.accept(space.id, "work", "b@y").unwrap();
    space.id
}

fn trust(on: &Device, pairing: &Pairing, proof: &lattice_sync::Signature, other: &Device) {
    let sas = pairing.sas();
    let addresses = [other.address()];
    on.ledger
        .trust(pairing, proof, &sas, "other", &addresses, 1)
        .unwrap();
}
