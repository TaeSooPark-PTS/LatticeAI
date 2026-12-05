use serde_json::{json, Value};

const INSTRUCTION: &str = "Apply the change below to the file and return the complete updated file in one fenced code block. Do not explain and do not change anything else.";

const RUST_FILE: &str = r#"use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub key: String,
    pub weight: f64,
    pub hits: u32,
}

pub struct Ledger {
    entries: HashMap<String, Entry>,
    limit: usize,
}

impl Ledger {
    pub fn new(limit: usize) -> Self {
        Self {
            entries: HashMap::new(),
            limit,
        }
    }

    pub fn record(&mut self, key: &str, weight: f64) {
        let entry = self.entries.entry(key.to_string()).or_insert(Entry {
            key: key.to_string(),
            weight: 0.0,
            hits: 0,
        });
        entry.weight += weight;
        entry.hits += 1;
        if self.entries.len() > self.limit {
            self.evict_lightest();
        }
    }

    fn evict_lightest(&mut self) {
        let lightest = self
            .entries
            .values()
            .min_by(|a, b| a.weight.total_cmp(&b.weight))
            .map(|entry| entry.key.clone());
        if let Some(key) = lightest {
            self.entries.remove(&key);
        }
    }

    pub fn heaviest(&self, count: usize) -> Vec<&Entry> {
        let mut all: Vec<&Entry> = self.entries.values().collect();
        all.sort_by(|a, b| b.weight.total_cmp(&a.weight));
        all.truncate(count);
        all
    }
}
"#;

const PYTHON_FILE: &str = r#"import json
from dataclasses import dataclass, field
from pathlib import Path


@dataclass
class Snapshot:
    name: str
    items: list = field(default_factory=list)
    version: int = 1

    def add(self, item):
        if item in self.items:
            return False
        self.items.append(item)
        return True

    def remove(self, item):
        if item not in self.items:
            return False
        self.items.remove(item)
        return True


def load(path):
    data = json.loads(Path(path).read_text(encoding="utf-8"))
    snapshot = Snapshot(name=data["name"], version=data.get("version", 1))
    for item in data.get("items", []):
        snapshot.add(item)
    return snapshot


def save(snapshot, path):
    payload = {
        "name": snapshot.name,
        "items": snapshot.items,
        "version": snapshot.version,
    }
    Path(path).write_text(json.dumps(payload, indent=2), encoding="utf-8")


def merge(left, right):
    merged = Snapshot(name=left.name, version=max(left.version, right.version))
    for item in left.items + right.items:
        merged.add(item)
    return merged
"#;

const TYPESCRIPT_FILE: &str = r#"export type Priority = "low" | "normal" | "high";

export interface Task {
  id: string;
  title: string;
  priority: Priority;
  done: boolean;
}

const RETRY_LIMIT = 3;
const PAGE_SIZE = 20;

export function createTask(id: string, title: string, priority: Priority = "normal"): Task {
  return { id, title, priority, done: false };
}

export function complete(task: Task): Task {
  return { ...task, done: true };
}

export function page(tasks: Task[], index: number): Task[] {
  const start = index * PAGE_SIZE;
  return tasks.slice(start, start + PAGE_SIZE);
}

export function byPriority(tasks: Task[]): Task[] {
  const order: Record<Priority, number> = { high: 0, normal: 1, low: 2 };
  return [...tasks].sort((a, b) => order[a.priority] - order[b.priority]);
}

export async function withRetry<T>(run: () => Promise<T>): Promise<T> {
  let lastError: unknown;
  for (let attempt = 0; attempt < RETRY_LIMIT; attempt += 1) {
    try {
      return await run();
    } catch (error) {
      lastError = error;
    }
  }
  throw lastError;
}
"#;

pub const CASES: [(&str, &str, &str); 3] = [
    (
        "rust",
        RUST_FILE,
        "Rename the method evict_lightest to evict_smallest everywhere it appears.",
    ),
    (
        "python",
        PYTHON_FILE,
        "Change the default version of Snapshot from 1 to 2, including the fallback in load.",
    ),
    (
        "typescript",
        TYPESCRIPT_FILE,
        "Change PAGE_SIZE from 20 to 50.",
    ),
];

pub fn requests(system: &str) -> Vec<Vec<Value>> {
    CASES
        .iter()
        .map(|(language, source, change)| {
            vec![
                json!({"role": "system", "content": system}),
                json!({"role": "user", "content": format!("{INSTRUCTION}\n\nChange: {change}\n\n```{language}\n{source}```")}),
            ]
        })
        .collect()
}
