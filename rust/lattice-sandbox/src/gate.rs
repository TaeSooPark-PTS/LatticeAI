use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use lattice_harness_api::code::{Diagnostic, GateKind, GateReport, Severity, StaticGate};
use lattice_harness_api::{BoxFuture, HarnessResult};
use tree_sitter::{Language, Parser, Tree};

use crate::checkers::{self, Checker};
use crate::config::SandboxConfig;
use crate::fsutil::{blocking, canonical_dir, relative_to, resolve_in_root};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum GrammarLanguage {
    Rust,
    Python,
    TypeScript,
    Tsx,
    JavaScript,
    Go,
    Java,
    Cpp,
    Json,
}

impl GrammarLanguage {
    pub fn from_path(path: &str) -> Option<Self> {
        let extension = Path::new(path)
            .extension()?
            .to_string_lossy()
            .to_ascii_lowercase();
        Some(match extension.as_str() {
            "rs" => Self::Rust,
            "py" | "pyi" => Self::Python,
            "ts" | "mts" | "cts" => Self::TypeScript,
            "tsx" => Self::Tsx,
            "js" | "mjs" | "cjs" | "jsx" => Self::JavaScript,
            "go" => Self::Go,
            "java" => Self::Java,
            "cc" | "cpp" | "cxx" | "hpp" | "hh" | "hxx" | "h" => Self::Cpp,
            "json" => Self::Json,
            _ => return None,
        })
    }

    pub fn language(self) -> Language {
        match self {
            Self::Rust => tree_sitter_rust::LANGUAGE.into(),
            Self::Python => tree_sitter_python::LANGUAGE.into(),
            Self::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Self::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Self::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            Self::Go => tree_sitter_go::LANGUAGE.into(),
            Self::Java => tree_sitter_java::LANGUAGE.into(),
            Self::Cpp => tree_sitter_cpp::LANGUAGE.into(),
            Self::Json => tree_sitter_json::LANGUAGE.into(),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::Python => "python",
            Self::TypeScript => "typescript",
            Self::Tsx => "tsx",
            Self::JavaScript => "javascript",
            Self::Go => "go",
            Self::Java => "java",
            Self::Cpp => "cpp",
            Self::Json => "json",
        }
    }
}

#[derive(Debug, Clone)]
pub struct TreeSitterGate {
    config: Arc<SandboxConfig>,
}

impl TreeSitterGate {
    pub fn new(config: SandboxConfig) -> Self {
        Self {
            config: Arc::new(config),
        }
    }
}

pub fn syntax_diagnostics(rel: &str, source: &str, language: GrammarLanguage) -> Vec<Diagnostic> {
    let mut parser = Parser::new();
    let error = |message: String| Diagnostic {
        gate: GateKind::Syntax,
        severity: Severity::Error,
        file: rel.to_string(),
        line: 0,
        column: 0,
        code: "syntax".to_string(),
        message,
    };
    if let Err(e) = parser.set_language(&language.language()) {
        return vec![error(format!(
            "grammar {} failed to load: {e}",
            language.label()
        ))];
    }
    match parser.parse(source, None) {
        Some(tree) => collect_errors(rel, &tree),
        None => vec![error("parser produced no tree".to_string())],
    }
}

fn collect_errors(rel: &str, tree: &Tree) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    let root = tree.root_node();
    if !root.has_error() {
        return out;
    }
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        if node.is_error() || node.is_missing() {
            let position = node.start_position();
            let message = if node.is_missing() {
                format!("missing {}", node.kind())
            } else {
                "unexpected syntax".to_string()
            };
            out.push(Diagnostic {
                gate: GateKind::Syntax,
                severity: Severity::Error,
                file: rel.to_string(),
                line: position.row as u32 + 1,
                column: position.column as u32 + 1,
                code: if node.is_missing() {
                    "syntax-missing".to_string()
                } else {
                    "syntax-error".to_string()
                },
                message,
            });
        }
        let descend = node.has_error() && !node.is_error() && cursor.goto_first_child();
        if descend {
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return out;
            }
        }
    }
}

struct SyntaxPass {
    diagnostics: Vec<Diagnostic>,
    skipped: Vec<String>,
    parsed: usize,
    present: Vec<(String, PathBuf)>,
}

fn syntax_pass(root: &str, files: &[String]) -> HarnessResult<SyntaxPass> {
    let root = canonical_dir(root)?;
    let mut pass = SyntaxPass {
        diagnostics: Vec::new(),
        skipped: Vec::new(),
        parsed: 0,
        present: Vec::new(),
    };
    for file in files {
        let abs = resolve_in_root(&root, file)?;
        let rel = relative_to(&root, &abs);
        if !abs.is_file() {
            pass.skipped.push(format!("syntax: {rel} does not exist"));
            continue;
        }
        pass.present.push((rel.clone(), abs.clone()));
        let Some(language) = GrammarLanguage::from_path(&rel) else {
            pass.skipped.push(format!("syntax: no grammar for {rel}"));
            continue;
        };
        match std::fs::read(&abs).map(String::from_utf8) {
            Ok(Ok(text)) => {
                pass.diagnostics
                    .extend(syntax_diagnostics(&rel, &text, language));
                pass.parsed += 1;
            }
            _ => pass.diagnostics.push(Diagnostic {
                gate: GateKind::Syntax,
                severity: Severity::Error,
                file: rel,
                line: 0,
                column: 0,
                code: "unreadable".to_string(),
                message: "file is unreadable or not UTF-8".to_string(),
            }),
        }
    }
    Ok(pass)
}

impl StaticGate for TreeSitterGate {
    fn check<'a>(
        &'a self,
        root: &'a str,
        files: Vec<String>,
    ) -> BoxFuture<'a, HarnessResult<GateReport>> {
        Box::pin(async move {
            let started = Instant::now();
            let owned_root = root.to_string();
            let pass = blocking(move || syntax_pass(&owned_root, &files)).await?;
            let mut diagnostics = pass.diagnostics;
            let mut skipped = pass.skipped;
            let mut gates_run = Vec::new();
            if pass.parsed > 0 {
                gates_run.push(GateKind::Syntax);
            }
            let canonical = canonical_dir(root)?;
            for checker in checkers::catalog() {
                let targets: Vec<(String, PathBuf)> = pass
                    .present
                    .iter()
                    .filter(|(rel, _)| checker.applies_to(rel))
                    .cloned()
                    .collect();
                if targets.is_empty() {
                    continue;
                }
                run_checker(
                    &self.config,
                    &canonical,
                    &checker,
                    &targets,
                    &mut diagnostics,
                    &mut gates_run,
                    &mut skipped,
                )
                .await;
            }
            let passed = gates_run.contains(&GateKind::Syntax)
                && !diagnostics.iter().any(|d| d.severity == Severity::Error);
            Ok(GateReport {
                passed,
                diagnostics,
                gates_run,
                skipped,
                duration_ms: started.elapsed().as_millis() as u64,
            })
        })
    }
}

async fn run_checker(
    config: &SandboxConfig,
    root: &Path,
    checker: &Checker,
    targets: &[(String, PathBuf)],
    diagnostics: &mut Vec<Diagnostic>,
    gates_run: &mut Vec<GateKind>,
    skipped: &mut Vec<String>,
) {
    let Some(program) = checkers::locate(&config.tool_dirs, checker.program) else {
        skipped.push(format!(
            "{} ({}): not installed",
            checker.program,
            checkers::gate_label(checker.gate)
        ));
        return;
    };
    match checkers::run(config, root, checker, &program, targets).await {
        Ok(found) => {
            diagnostics.extend(found);
            if !gates_run.contains(&checker.gate) {
                gates_run.push(checker.gate);
            }
        }
        Err(reason) => skipped.push(format!(
            "{} ({}): {reason}",
            checker.program,
            checkers::gate_label(checker.gate)
        )),
    }
}
