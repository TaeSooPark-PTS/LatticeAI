//! Reads the code cells of a Jupyter notebook or of a Python file with `# %%` marks, and writes
//! the notebook that ran.

use lattice_pack_sdk::{PackError, PackResult};
use serde_json::{json, Map, Value};

const MOST_CELLS: usize = 2_000;

pub struct Notebook {
    whole: Value,
    /// Places of the code cells among all cells.
    places: Vec<usize>,
    pub sources: Vec<String>,
    /// What each code cell shows in the file that was given, when it shows anything.
    pub saved: Vec<Option<Vec<Value>>>,
}

fn bad(message: impl Into<String>) -> PackError {
    PackError::invalid(message).at("/notebook")
}

/// A text of the format, which may be cut into lines.
pub fn joined(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(lines)) => lines.iter().filter_map(Value::as_str).collect(),
        _ => String::new(),
    }
}

impl Notebook {
    pub fn read(name: &str, bytes: &[u8]) -> PackResult<Self> {
        let text = std::str::from_utf8(bytes)
            .map_err(|_| bad("the notebook is not UTF-8 text"))?
            .trim_start_matches('\u{feff}');
        let whole = if name.to_ascii_lowercase().ends_with(".py") {
            from_script(text)
        } else {
            serde_json::from_str(text)
                .map_err(|error| bad(format!("this is no notebook: {error}")))?
        };
        Self::from_value(whole)
    }

    fn from_value(whole: Value) -> PackResult<Self> {
        if whole.get("nbformat").and_then(Value::as_u64) != Some(4) {
            return Err(PackError::unsupported(
                "only notebooks of format 4 can run; save this one again with a current Jupyter",
            )
            .at("/notebook"));
        }
        let about = &whole["metadata"];
        let language = about["language_info"]["name"]
            .as_str()
            .or_else(|| about["kernelspec"]["language"].as_str())
            .unwrap_or("python");
        if !language.eq_ignore_ascii_case("python") {
            return Err(PackError::unsupported(format!(
                "this notebook is written in {language}; only Python notebooks can run"
            ))
            .at("/notebook"));
        }
        let cells = whole["cells"]
            .as_array()
            .ok_or_else(|| bad("the notebook has no cells"))?;
        let mut places = Vec::new();
        let mut sources = Vec::new();
        let mut saved = Vec::new();
        for (place, cell) in cells.iter().enumerate() {
            if cell["cell_type"] != "code" {
                continue;
            }
            places.push(place);
            let skipped = cell["metadata"]["tags"]
                .as_array()
                .is_some_and(|tags| tags.iter().any(|tag| tag == "skip-execution"));
            sources.push(if skipped {
                String::new()
            } else {
                joined(cell.get("source"))
            });
            saved.push(
                cell["outputs"]
                    .as_array()
                    .filter(|outputs| !outputs.is_empty() && !skipped)
                    .cloned(),
            );
        }
        if places.is_empty() {
            return Err(bad("the notebook has no code cells"));
        }
        if places.len() > MOST_CELLS {
            return Err(bad(format!("more than {MOST_CELLS} code cells")));
        }
        Ok(Self {
            whole,
            places,
            sources,
            saved,
        })
    }

    /// The notebook with these outputs. A cell without outputs did not run.
    pub fn with_outputs(&self, outputs: &[Option<Vec<Value>>], root: &str) -> PackResult<Vec<u8>> {
        let mut whole = self.whole.clone();
        for (number, (place, shown)) in self.places.iter().zip(outputs).enumerate() {
            let cell = &mut whole["cells"][*place];
            let count = shown.as_ref().map(|_| number + 1);
            let shown: Vec<Value> = shown
                .iter()
                .flatten()
                .cloned()
                .map(|mut output| {
                    if output["output_type"] == "execute_result" {
                        output["execution_count"] = json!(count);
                    }
                    output
                })
                .collect();
            cell["outputs"] = Value::Array(shown);
            cell["execution_count"] = json!(count);
        }
        if !whole["metadata"].is_object() {
            whole["metadata"] = Value::Object(Map::new());
        }
        whole["metadata"]["lattice"] = json!({ "run": root });
        let mut bytes = serde_json::to_vec_pretty(&whole)
            .map_err(|error| PackError::internal(error.to_string()))?;
        bytes.push(b'\n');
        Ok(bytes)
    }
}

/// Splits a script at its `# %%` marks. A mark that names a text cell starts one.
fn from_script(text: &str) -> Value {
    let mut cells: Vec<(bool, Vec<&str>)> = vec![(true, Vec::new())];
    for line in text.lines() {
        let mark = line
            .strip_prefix("# %%")
            .or_else(|| line.strip_prefix("#%%"));
        match mark {
            Some(rest) if !rest.starts_with('%') => {
                let code = !(rest.contains("[markdown]")
                    || rest.contains("[md]")
                    || rest.contains("[raw]"));
                cells.push((code, Vec::new()));
            }
            _ => {
                if let Some((_, lines)) = cells.last_mut() {
                    lines.push(line);
                }
            }
        }
    }
    let cells: Vec<Value> = cells
        .into_iter()
        .map(|(code, lines)| (code, lines.join("\n").trim_matches('\n').to_owned()))
        .filter(|(_, source)| !source.trim().is_empty())
        .map(|(code, source)| {
            if code {
                json!({ "cell_type": "code", "metadata": {}, "execution_count": null, "outputs": [], "source": source })
            } else {
                let plain: Vec<&str> = source
                    .lines()
                    .map(|line| line.strip_prefix("# ").or_else(|| line.strip_prefix('#')).unwrap_or(line))
                    .collect();
                json!({ "cell_type": "markdown", "metadata": {}, "source": plain.join("\n") })
            }
        })
        .collect();
    json!({
        "nbformat": 4,
        "nbformat_minor": 4,
        "metadata": {
            "kernelspec": { "display_name": "Python 3", "language": "python", "name": "python3" },
            "language_info": { "name": "python" },
        },
        "cells": cells,
    })
}

#[cfg(test)]
mod tests {
    use super::Notebook;

    #[test]
    fn a_script_is_cut_at_its_marks() -> Result<(), String> {
        let text = "import math\n\n# %% [markdown]\n# 제목\n# 설명\n\n# %% 합계\nprint(1)\n\n#%%\n\n# %%\nx = 1  # %% not a mark\n";
        let notebook =
            Notebook::read("분석.py", text.as_bytes()).map_err(|error| error.to_string())?;
        assert_eq!(
            notebook.sources,
            ["import math", "print(1)", "x = 1  # %% not a mark"]
        );
        assert_eq!(notebook.whole["cells"][1]["source"], "제목\n설명");
        Ok(())
    }
}
