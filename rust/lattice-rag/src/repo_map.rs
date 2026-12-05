use std::collections::BTreeSet;
use std::path::Path;

use lattice_base::tokens::{char_token_quarters, quarters_to_tokens};
use lattice_harness_api::retrieval::{RepoMap, RepoMapRequest, SymbolRef};

use crate::code_graph::{normalize_relative, RepoIndex};

struct Budget {
    limit: u32,
    quarters: u64,
}

impl Budget {
    fn cost(line: &str) -> u64 {
        line.chars()
            .map(|c| u64::from(char_token_quarters(c)))
            .sum()
    }

    fn fits(&self, lines: &[&str]) -> bool {
        if self.limit == 0 {
            return true;
        }
        let extra: u64 = lines.iter().map(|line| Self::cost(line)).sum();
        quarters_to_tokens(self.quarters + extra) <= self.limit as usize
    }

    fn take(&mut self, line: &str, text: &mut String) {
        self.quarters += Self::cost(line);
        text.push_str(line);
    }
}

fn ranked_files(index: &RepoIndex, root: &Path, request: &RepoMapRequest) -> Vec<String> {
    let focus_files: BTreeSet<String> = request
        .focus_files
        .iter()
        .filter_map(|raw| normalize_relative(root, raw).ok())
        .collect();
    let focus_symbols: BTreeSet<&str> = request.focus_symbols.iter().map(String::as_str).collect();
    let counts = index.reference_counts();
    let mut files: Vec<(u8, u64, &String)> = index
        .files
        .iter()
        .filter(|(_, parsed)| !parsed.definitions.is_empty())
        .map(|(file, parsed)| {
            let tier = if focus_files.contains(file) {
                0
            } else if parsed
                .definitions
                .iter()
                .any(|d| focus_symbols.contains(d.name.as_str()))
            {
                1
            } else {
                2
            };
            (tier, counts.get(file).copied().unwrap_or(0), file)
        })
        .collect();
    files.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)).then(a.2.cmp(b.2)));
    files.into_iter().map(|(_, _, file)| file.clone()).collect()
}

fn ordered_symbols(symbols: &[SymbolRef]) -> Vec<&SymbolRef> {
    let mut ordered: Vec<&SymbolRef> = symbols.iter().collect();
    ordered.sort_by(|a, b| a.line.cmp(&b.line).then(a.name.cmp(&b.name)));
    ordered
}

pub fn render_repo_map(index: &RepoIndex, root: &Path, request: &RepoMapRequest) -> RepoMap {
    let mut budget = Budget {
        limit: request.token_budget,
        quarters: 0,
    };
    let mut text = String::new();
    let mut files = 0usize;
    let mut symbols = 0usize;
    let mut truncated = false;
    'files: for file in ranked_files(index, root, request) {
        let Some(parsed) = index.files.get(&file) else {
            continue;
        };
        let ordered = ordered_symbols(&parsed.definitions);
        let header = format!("{file}\n");
        let first = format!("  {}\n", ordered[0].signature);
        if !budget.fits(&[&header, &first]) {
            truncated = true;
            break;
        }
        budget.take(&header, &mut text);
        files += 1;
        for symbol in ordered {
            let line = format!("  {}\n", symbol.signature);
            if !budget.fits(&[&line]) {
                truncated = true;
                break 'files;
            }
            budget.take(&line, &mut text);
            symbols += 1;
        }
    }
    let tokens = u32::try_from(quarters_to_tokens(budget.quarters)).unwrap_or(u32::MAX);
    RepoMap {
        text,
        tokens,
        files,
        symbols,
        truncated,
    }
}
