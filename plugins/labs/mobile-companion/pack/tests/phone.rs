//! The pack against a phone that is written here again from the description of its messages.

use std::error::Error;

use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{Bytes, Content, ErrorCode, Host, Outcome, PackError, PackResult};
use mobile_companion_pack::delivery::{challenge, HELLO, MEMO};
use mobile_companion_pack::seal::{close, new_key, point};
use mobile_companion_pack::MobileCompanion;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use p256::PublicKey;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

type Checked<T = ()> = Result<T, Box<dyn Error>>;

struct Phone {
    device: String,
    secret: Vec<u8>,
    computer: PublicKey,
    lock: SigningKey,
    number: u64,
    host: &'static str,
    recognized: bool,
}

fn text(content: &str) -> (Value, Vec<u8>) {
    let about = json!({"kind": "text", "media_type": "text/plain", "made_ms": 5});
    (about, content.as_bytes().to_vec())
}

fn framed(head: &Value, rest: &[u8]) -> Vec<u8> {
    let head = head.to_string();
    let length = (head.len() as u32).to_be_bytes();
    [&length, head.as_bytes(), rest].concat()
}

impl Phone {
    fn scan(answer: &Value) -> Checked<Self> {
        let fragment = answer["nearby"]["fragment"].as_str().unwrap_or_default();
        let part = |name: &str| {
            let found = fragment.split('&').find_map(|part| part.strip_prefix(name));
            found.unwrap_or_default().to_string()
        };
        Ok(Self {
            device: part("device="),
            secret: URL_SAFE_NO_PAD.decode(part("secret="))?,
            computer: PublicKey::from_sec1_bytes(&URL_SAFE_NO_PAD.decode(part("key="))?)?,
            lock: SigningKey::from(new_key()?),
            number: 0,
            host: "desk.local",
            recognized: true,
        })
    }

    fn hello(&self) -> PackResult<Vec<u8>> {
        let key = PublicKey::from(*self.lock.verifying_key());
        let hello = json!({
            "secret": STANDARD.encode(&self.secret), "key": STANDARD.encode(point(&key)), "host": "desk.local"
        });
        let hello = hello.to_string();
        let sealed = close(&self.computer, hello.as_bytes(), HELLO, &self.device)?;
        Ok(framed(
            &json!({"kind": "hello", "device": self.device}),
            &sealed,
        ))
    }

    fn batch(&mut self, memos: &[(Value, Vec<u8>)]) -> PackResult<Vec<u8>> {
        self.number += 1;
        let sealed: Vec<Vec<u8>> = memos
            .iter()
            .map(|(about, content)| {
                let memo = framed(about, content);
                close(&self.computer, &memo, MEMO, &self.device)
            })
            .collect::<PackResult<_>>()?;
        let parts: Vec<&[u8]> = sealed.iter().map(Vec::as_slice).collect();
        let wanted = challenge(&self.device, self.number, &parts);
        let client = json!({
            "type": "webauthn.get", "challenge": URL_SAFE_NO_PAD.encode(wanted),
            "origin": format!("https://{}:4855", self.host), "crossOrigin": false
        });
        let client = client.to_string();
        let flags = if self.recognized { 5 } else { 1 };
        let about = [&Sha256::digest(self.host)[..], &[flags, 0, 0, 0, 0]].concat();
        let signed = [&about[..], &Sha256::digest(&client)].concat();
        let signature: Signature = self.lock.sign(&signed);
        let head = json!({
            "kind": "batch", "device": self.device, "number": self.number,
            "sizes": sealed.iter().map(Vec::len).collect::<Vec<_>>(),
            "proof": {
                "client": STANDARD.encode(client), "authenticator": STANDARD.encode(about),
                "signature": STANDARD.encode(signature.to_der())
            }
        });
        Ok(framed(&head, &sealed.concat()))
    }
}

/// The computer, which keeps its records between runs.
struct Computer(Vec<(String, Vec<u8>)>);

impl Computer {
    fn run(&mut self, action: &str, input: Value, files: &[&[u8]]) -> PackResult<Outcome> {
        let mut host = MemoryHost::for_pack::<MobileCompanion>()?;
        for (key, value) in &self.0 {
            host = host.record(key, value);
        }
        for (at, file) in files.iter().enumerate() {
            let name = format!("{at}.sealed");
            host = host.file("memos", &name, "application/octet-stream", file);
        }
        let outcome = host.run::<MobileCompanion>(action, input)?;
        let kept = host.store_scan("device/", None, 100)?;
        self.0 = kept
            .into_iter()
            .map(|entry| (entry.key, entry.value.0))
            .collect();
        Ok(outcome)
    }

    fn pair(&mut self) -> Checked<Phone> {
        let answer = self.run("pair", json!({"name": "내 휴대폰"}), &[])?;
        assert_eq!(
            answer.output["nearby"]["box"].as_str().map(str::len),
            Some(64)
        );
        Phone::scan(&answer.output)
    }

    /// Texts that came in and how many deliveries were refused.
    fn receive(&mut self, files: &[&[u8]]) -> Result<(Vec<String>, usize), PackError> {
        let outcome = self.run("receive", json!({}), files)?;
        let list = |name: &str| outcome.output[name].as_array().cloned().unwrap_or_default();
        let memos = list("memos");
        let texts = memos
            .iter()
            .map(|memo| memo["text"].as_str().unwrap_or_default().to_string());
        Ok((texts.collect(), list("refused").len()))
    }
}

#[test]
fn a_phone_hands_over_notes_voice_and_photos() -> Checked {
    let mut computer = Computer(Vec::new());
    let mut phone = computer.pair()?;
    let voice = json!({"kind": "voice", "media_type": "audio/webm;codecs=opus", "made_ms": 3});
    let photo = json!({"kind": "photo", "media_type": "image/jpeg", "made_ms": 9});
    let batch = phone.batch(&[text("우유 사기"), (voice, vec![1; 9]), (photo, vec![2; 7])])?;
    let hello = phone.hello()?;
    let outcome = computer.run("receive", json!({}), &[&batch, &hello])?;
    let memos = outcome.output["memos"].as_array().cloned();
    let memos = memos.unwrap_or_default();
    let kinds: Vec<_> = memos
        .iter()
        .map(|memo| (&memo["kind"], &memo["file"]))
        .collect();
    let expected = json!([
        ["voice", "memo-001.webm"],
        ["text", "memo-002.txt"],
        ["photo", "memo-003.jpg"]
    ]);
    assert_eq!(json!(kinds), expected);
    assert_eq!(outcome.output["memos"][1]["text"], "우유 사기");
    assert_eq!(outcome.output["memos"][1]["phone"], "내 휴대폰");
    assert_eq!(outcome.files[0].media_type, "audio/webm");
    assert_eq!(outcome.files[2].content, Content::Inline(Bytes(vec![2; 7])));
    Ok(())
}

#[test]
fn a_delivery_counts_once_and_order_does_not_matter() -> Checked {
    let mut computer = Computer(Vec::new());
    let mut phone = computer.pair()?;
    let (first, second) = (phone.batch(&[text("one")])?, phone.batch(&[text("two")])?);
    let waiting = computer.receive(&[&second]).err().ok_or("it went well")?;
    assert_eq!(
        waiting.code,
        ErrorCode::Denied,
        "nothing is lost before the hello"
    );
    let hello = phone.hello()?;
    assert_eq!(computer.receive(&[&second, &hello])?.0, ["two"]);
    assert_eq!(computer.receive(&[&first])?.0, ["one"]);
    let again = computer.receive(&[&first, &second, &hello])?;
    assert_eq!(again, (Vec::new(), 3));
    Ok(())
}

#[test]
fn nothing_gets_in_without_the_owner() -> Checked {
    let mut computer = Computer(Vec::new());
    let mut phone = computer.pair()?;
    assert_eq!(computer.receive(&[&phone.hello()?])?.1, 0);
    let good = phone.batch(&[text("note")])?;

    let mut attacks: Vec<(&str, Vec<u8>)> = Vec::new();
    let mut other = Phone {
        lock: SigningKey::from(new_key()?),
        ..Phone::scan_like(&phone)
    };
    attacks.push(("another key", other.batch(&[text("x")])?));
    let mut elsewhere = Phone {
        host: "evil.local",
        ..Phone::scan_like(&phone)
    };
    attacks.push(("another page", elsewhere.batch(&[text("x")])?));
    let mut unseen = Phone {
        recognized: false,
        ..Phone::scan_like(&phone)
    };
    attacks.push(("no fingerprint", unseen.batch(&[text("x")])?));
    let mut last = good.clone();
    last[good.len() - 1] ^= 1;
    attacks.push(("a changed memo", last));
    attacks.push(("a missing end", good[..good.len() - 1].to_vec()));
    attacks.push(("a longer end", [&good[..], b"x"].concat()));
    attacks.push(("a second hello", other.hello()?));
    attacks.push(("nothing", Vec::new()));
    let strange = json!({"kind": "photo", "media_type": "text/html", "made_ms": 1});
    let mut same = Phone {
        number: 6,
        ..Phone::scan_like(&phone)
    };
    attacks.push(("another kind of file", same.batch(&[(strange, vec![1])])?));
    for (what, attack) in &attacks {
        assert_eq!(computer.receive(&[attack])?, (Vec::new(), 1), "{what}");
    }
    assert_eq!(computer.receive(&[&good])?.0, ["note"]);
    Ok(())
}

impl Phone {
    fn scan_like(phone: &Self) -> Self {
        Self {
            device: phone.device.clone(),
            secret: phone.secret.clone(),
            lock: phone.lock.clone(),
            ..*phone
        }
    }
}

#[test]
fn a_lost_phone_is_cut_off_and_its_memos_stay_closed() -> Checked {
    let mut computer = Computer(Vec::new());
    let mut phone = computer.pair()?;
    computer.receive(&[&phone.hello()?])?;
    let kept = phone.batch(&[text("secret")])?;
    let device = json!({"device": phone.device});
    let phones = computer.run("revoke", device.clone(), &[])?.output;
    assert_eq!(phones["phones"][0]["state"], "revoked");
    assert_eq!(
        computer.receive(&[&kept, &phone.hello()?])?,
        (Vec::new(), 2)
    );
    let record = String::from_utf8(computer.0[0].1.clone())?;
    assert!(record.contains(r#""key":null"#), "{record}");
    let phones = computer.run("forget", device.clone(), &[])?.output;
    assert_eq!(phones, json!({"phones": []}));
    assert_eq!(computer.receive(&[&kept])?, (Vec::new(), 1));
    let gone = computer
        .run("revoke", device, &[])
        .err()
        .ok_or("it went well")?;
    assert_eq!(gone.code, ErrorCode::NotFound);
    Ok(())
}

#[test]
fn there_is_an_end_to_the_list_of_phones() -> Checked {
    let mut computer = Computer(Vec::new());
    for _ in 0..16 {
        computer.pair()?;
    }
    let full = computer
        .run("pair", json!({"name": "a"}), &[])
        .err()
        .ok_or("it went well")?;
    assert_eq!(full.code, ErrorCode::LimitExceeded);
    let unnamed = Computer(Vec::new()).run("pair", json!({"name": " "}), &[]);
    assert_eq!(
        unnamed.err().ok_or("it went well")?.code,
        ErrorCode::InvalidInput
    );
    Ok(())
}
