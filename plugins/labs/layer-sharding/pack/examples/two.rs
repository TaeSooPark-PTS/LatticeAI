//! Two programs beside each other, to measure what a second computer gives.
//!
//! `two make <folder> <width> <layers>` writes a model that knows nothing.
//! `two help <port> <folder>` waits for the other one.
//! `two ask <port> <folder> <texts> <words> <milliseconds>` measures both ways. The last number
//! is added to every way there and back.

use std::error::Error;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{ErrorCode, PackError, PackResult, Request};
use layer_sharding_pack::line::Wire;
use layer_sharding_pack::work::{alone, help, Pair, Told};
use layer_sharding_pack::LayerSharding;
use serde_json::json;
use small_model::base::files;
use small_model::files::{write, Exact};
use small_model::math::Dice;
use small_model::{Config, Model};

const SECRET: &[u8] = &[7; 32];

struct Way {
    out: Mutex<TcpStream>,
    seen: Receiver<(Instant, Vec<u8>)>,
    late: Duration,
}

fn gone(error: impl Error) -> PackError {
    PackError::new(ErrorCode::Unavailable, error.to_string())
}

impl Way {
    fn new(stream: TcpStream, late: Duration) -> std::io::Result<Self> {
        stream.set_nodelay(true)?;
        let mut from = stream.try_clone()?;
        let (send, seen) = channel();
        std::thread::spawn(move || {
            let mut size = [0; 4];
            while from.read_exact(&mut size).is_ok() {
                let mut frame = vec![0; u32::from_le_bytes(size) as usize];
                if from.read_exact(&mut frame).is_err()
                    || send.send((Instant::now(), frame)).is_err()
                {
                    return;
                }
            }
        });
        Ok(Self {
            out: Mutex::new(stream),
            seen,
            late,
        })
    }
}

impl Wire for Way {
    fn send(&self, frame: &[u8]) -> PackResult<()> {
        let mut out = self.out.lock().map_err(gone)?;
        let size = u32::try_from(frame.len()).map_err(gone)?;
        out.write_all(&[&size.to_le_bytes()[..], frame].concat())
            .map_err(gone)
    }

    fn receive(&self, wait: Duration) -> PackResult<Option<Vec<u8>>> {
        match self.seen.recv_timeout(wait) {
            Ok((came, frame)) => {
                std::thread::sleep(self.late.saturating_sub(came.elapsed()));
                Ok(Some(frame))
            }
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(error) => Err(gone(error)),
        }
    }

    fn stopped(&self) -> bool {
        false
    }
}

fn computer(folder: &str, action: &str) -> PackResult<(MemoryHost, Request)> {
    let mut host = MemoryHost::for_pack::<LayerSharding>()?;
    for name in ["config.json", "model.safetensors"] {
        let bytes = std::fs::read(format!("{folder}/{name}")).map_err(gone)?;
        host = host.file("model", name, "application/octet-stream", &bytes);
    }
    let request = host.request(action, json!({}));
    Ok((host, request))
}

fn make(folder: &str, width: usize, layers: usize) -> Result<(), Box<dyn Error>> {
    let config = json!({
        "model_type": "llama", "vocab_size": 256, "hidden_size": width,
        "intermediate_size": width * 8 / 3 / 64 * 64, "num_hidden_layers": layers,
        "num_attention_heads": width / 64, "num_key_value_heads": width / 128,
        "tie_word_embeddings": true,
    });
    let text = config.to_string();
    let model = Model::blank(Config::read(text.as_bytes())?, &mut Dice(7));
    std::fs::create_dir_all(folder)?;
    std::fs::write(format!("{folder}/config.json"), text)?;
    let weights = write(&model.named(), &json!({}), Exact::Half);
    std::fs::write(format!("{folder}/model.safetensors"), weights)?;
    Ok(())
}

fn pace(told: &Told) -> f64 {
    told.words as f64 / told.seconds
}

fn main() -> Result<(), Box<dyn Error>> {
    let given: Vec<String> = std::env::args().skip(1).collect();
    let given: Vec<&str> = given.iter().map(String::as_str).collect();
    let mut out = std::io::stdout();
    match &given[..] {
        ["make", folder, width, layers] => make(folder, width.parse()?, layers.parse()?)?,
        ["help", port, folder] => {
            let (host, request) = computer(folder, "help")?;
            let files = files(&host, &request, "model")?;
            let listener = TcpListener::bind(("127.0.0.1", port.parse()?))?;
            let wire = Way::new(listener.accept()?.0, Duration::ZERO)?;
            let helped = help(&files, &wire, SECRET, Duration::from_secs(20))?;
            writeln!(out, "{helped:?}")?;
        }
        ["ask", port, folder, texts, words, late] => {
            let (host, request) = computer(folder, "ask")?;
            let files = files(&host, &request, "model")?;
            let late = Duration::from_secs_f64(late.parse::<f64>()? / 1e3);
            let stream = TcpStream::connect(("127.0.0.1", port.parse::<u16>()?))?;
            let wire = Way::new(stream, late)?;
            let mut pair = Pair::meet(&files, &wire, SECRET)?;
            writeln!(out, "{:?}", pair.costs)?;
            for count in [1, texts.parse()?] {
                let asked = vec![files.words.numbers("Two computers, one model.")?; count];
                let single = alone(&files, &asked, words.parse()?, || false)?;
                let cut = pair.costs.best(count).ok_or("no cut fits")?;
                let both = pair.answer(cut.own, &asked, words.parse()?)?;
                let (one, two) = (pace(&single), pace(&both));
                let expected = pair.costs.gain(&cut).unwrap_or(f64::NAN);
                writeln!(
                    out,
                    "{count} texts: {one:.1} words/s alone, {two:.1} with {} layers here, {:.2} times (expected {expected:.2}), same answers {}",
                    cut.own,
                    two / one,
                    single.answers == both.answers
                )?;
            }
            pair.end()?;
        }
        _ => return Err("see the first lines of this program".into()),
    }
    Ok(())
}
