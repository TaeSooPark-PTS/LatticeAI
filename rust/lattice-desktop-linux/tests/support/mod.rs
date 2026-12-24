//! A program to act on and the patience to wait for it.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::thread;
use std::time::{Duration, Instant};

pub const SOON: Duration = Duration::from_secs(5);

/// Tries until it works.
pub fn soon<T>(what: &str, mut attempt: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + SOON;
    loop {
        if let Some(found) = attempt() {
            return found;
        }
        assert!(Instant::now() < deadline, "never happened: {what}");
        thread::sleep(Duration::from_millis(20));
    }
}

pub struct Target {
    pub child: Child,
    pub lines: Receiver<String>,
}

impl Target {
    pub fn open() -> Self {
        Self::run(include_str!("../target.py"), &[])
    }

    pub fn run(program: &str, given: &[&str]) -> Self {
        let python = std::env::var("LATTICE_PYTHON").unwrap_or_else(|_| "python3".into());
        let mut child = Command::new(python)
            .args(["-c", program])
            .args(given)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("target");
        let output = child.stdout.take().expect("output");
        let (send, lines) = channel();
        thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if send.send(line).is_err() {
                    return;
                }
            }
        });
        let target = Self { child, lines };
        target.wait("ready");
        target
    }

    /// Writes a line to the program.
    pub fn tell(&mut self, line: &str) {
        let input = self.child.stdin.as_mut().expect("input");
        writeln!(input, "{line}").expect("a line");
    }

    /// The numbers of the next line that starts with `name`.
    pub fn wait(&self, name: &str) -> Vec<i64> {
        let deadline = Instant::now() + SOON;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let line = self
                .lines
                .recv_timeout(left)
                .unwrap_or_else(|_| panic!("no {name}"));
            let mut parts = line.split(' ');
            if parts.next() == Some(name) {
                return parts.filter_map(|part| part.parse().ok()).collect();
            }
        }
    }
}

impl Drop for Target {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
