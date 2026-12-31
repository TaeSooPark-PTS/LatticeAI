//! The shipped program with a data folder of its own.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use axum::http::Method;
use lattice_egress::header::{AUTHORIZATION, CONTENT_TYPE};
use serde_json::Value;
use tokio::process::{Child, Command};

use crate::common::{self, FakeWorker};

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    listener.local_addr().expect("addr").port()
}

/// The data folder of one person, used by one shipped program after another.
pub struct Home {
    folder: tempfile::TempDir,
    worker: FakeWorker,
}

/// A running program.
pub struct Running {
    child: Child,
    pub base: String,
    pub http: lattice_egress::Client,
    discovery: PathBuf,
    log: PathBuf,
}

impl Home {
    pub async fn new() -> Self {
        Self {
            folder: tempfile::tempdir().unwrap(),
            worker: FakeWorker::start().await,
        }
    }

    pub fn data(&self) -> PathBuf {
        self.folder.path().join("data")
    }

    pub fn folder(&self) -> &Path {
        self.folder.path()
    }

    /// The folder where the program looks for other programs first.
    pub fn programs(&self) -> PathBuf {
        self.folder().join("bin")
    }

    pub fn launch(&self) -> Running {
        let port = free_port();
        let discovery = self.folder.path().join("home").join("host.json");
        let _ = std::fs::remove_file(&discovery);
        let inherited = std::env::var_os("PATH").unwrap_or_default();
        let folders = std::iter::once(self.programs()).chain(std::env::split_paths(&inherited));
        let path = std::env::join_paths(folders).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_lattice-host"));
        if cfg!(windows) {
            // WHY: DPAPI belongs to the signed-in user, so no test could make it forget the key.
            command.env("LATTICEAI_VAULT_KEYSTORE", "software");
        }
        let log = self.folder.path().join("host.log");
        let output = std::fs::File::create(&log).unwrap();
        let child = command
            .args(["--no-spawn", "--port", &port.to_string()])
            .args(["--worker-port", &self.worker.port().to_string()])
            .env("LATTICEAI_DATA_DIR", self.data())
            .env("LATTICEAI_AGENT_ROOT", self.folder.path().join("agent"))
            .env("LATTICEAI_HOST_DISCOVERY", &discovery)
            .env("LATTICEAI_MODEL_DIRS", self.folder.path().join("model"))
            .env("HOME", self.folder.path())
            .env("PATH", path)
            .env_remove("LATTICEAI_LOCAL_TOKEN")
            .stdout(Stdio::from(output.try_clone().unwrap()))
            .stderr(Stdio::from(output))
            .kill_on_drop(true)
            .spawn()
            .expect("spawn lattice-host");
        Running {
            child,
            base: format!("http://127.0.0.1:{port}"),
            http: common::client(),
            discovery,
            log,
        }
    }

    /// Starts the program and waits for the product.
    pub async fn start(&self) -> Running {
        let mut running = self.launch();
        running.product().await;
        running
    }

    /// The files below the data folder that contain `text`.
    pub fn files_with(&self, text: &str) -> Vec<String> {
        fn walk(folder: &Path, text: &[u8], found: &mut Vec<String>) {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, text, found);
                } else if std::fs::read(&path)
                    .is_ok_and(|bytes| bytes.windows(text.len()).any(|part| part == text))
                {
                    found.push(path.file_name().unwrap().to_string_lossy().into_owned());
                }
            }
        }
        let mut found = Vec::new();
        walk(&self.data(), text.as_bytes(), &mut found);
        found
    }

    pub fn forget_this_device(&self) {
        let keys = self.data().join(lattice_vault::KEY_FOLDER);
        for entry in std::fs::read_dir(keys).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|kind| kind == "device-key") {
                std::fs::remove_file(path).unwrap();
            }
        }
    }
}

impl Running {
    pub async fn product(&mut self) {
        let mut last = String::new();
        for _ in 0..400 {
            let health = self.http.get(format!("{}/host/health", self.base));
            last = match health.send().await {
                Ok(answer) if answer.status() == 200 => return,
                Ok(answer) => answer.text().await.unwrap_or_default(),
                Err(error) => error.to_string(),
            };
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let said = std::fs::read(&self.log).unwrap_or_default();
        panic!(
            "the product never answered on {} but {last}, its state is {:?}, and it said:\n{}",
            self.base,
            self.child.try_wait(),
            String::from_utf8_lossy(&said)
        );
    }

    /// Waits until the door says `state`.
    pub async fn door(&self, state: &str) -> Value {
        for _ in 0..400 {
            if let Ok(answer) = self
                .http
                .get(format!("{}/vault/door", self.base))
                .send()
                .await
            {
                if let Ok(door) = answer.json::<Value>().await {
                    if door["state"] == state {
                        return door;
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the door never was {state}");
    }

    pub async fn ask(&self, method: Method, path: &str, body: Value) -> (u16, Value) {
        self.ask_with(method, path, body, &[]).await
    }

    pub async fn ask_with(
        &self,
        method: Method,
        path: &str,
        body: Value,
        headers: &[(&str, &str)],
    ) -> (u16, Value) {
        let published: Value =
            serde_json::from_str(&std::fs::read_to_string(&self.discovery).unwrap()).unwrap();
        let token = published["token"].as_str().unwrap();
        let mut request = self
            .http
            .request(method.clone(), format!("{}{path}", self.base))
            .header(AUTHORIZATION, format!("Bearer {token}"));
        if method != Method::GET {
            request = request
                .header(CONTENT_TYPE, "application/json")
                .body(body.to_string());
        }
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let answer = request.send().await.unwrap();
        let status = answer.status().as_u16();
        (status, answer.json().await.unwrap_or(Value::Null))
    }

    pub async fn ok(&self, method: Method, path: &str, body: Value) -> Value {
        let (status, answer) = self.ask(method, path, body).await;
        assert_eq!(status, 200, "{path}: {answer}");
        answer
    }

    pub async fn vault(&self) -> Value {
        self.ok(Method::GET, "/api/vault", Value::Null).await
    }

    /// Ends the program at once, as a power cut does.
    pub async fn cut(mut self) {
        self.child.kill().await.unwrap();
    }

    /// Asks the program to end, and waits until it is gone.
    pub async fn stop(mut self) {
        let pid = i32::try_from(self.child.id().unwrap()).unwrap();
        #[cfg(unix)]
        nix_kill(pid);
        #[cfg(not(unix))]
        let _ = (pid, self.child.start_kill());
        tokio::time::timeout(Duration::from_secs(20), self.child.wait())
            .await
            .expect("the program ends")
            .unwrap();
    }
}

#[cfg(unix)]
fn nix_kill(pid: i32) {
    let ended = std::process::Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .status()
        .unwrap();
    assert!(ended.success());
}
