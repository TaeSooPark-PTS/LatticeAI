use std::io::Read;

use lattice_egress::Method;
use serde_json::json;

use super::{body, failure, usage, Args, Gateway, Result};

pub const USAGE: &str = "stream <hook zsh|hook bash|terminal>";
const MOST: u64 = 16 * 1024;

/// The command goes through a pipe, so that no list of processes shows it.
const ZSH: &str = r#"autoload -Uz add-zsh-hook
__ltcai_note() { { print -rn -- "$1" | ltcai stream terminal; } >/dev/null 2>&1 &! }
add-zsh-hook preexec __ltcai_note"#;
const BASH: &str = r#"__ltcai_last=$(HISTTIMEFORMAT= history 1)
__ltcai_note() {
  local line
  line=$(HISTTIMEFORMAT= history 1)
  [ "$line" = "$__ltcai_last" ] && return
  __ltcai_last=$line
  ( printf '%s' "${line#*[0-9]  }" | ltcai stream terminal >/dev/null 2>&1 & )
}
PROMPT_COMMAND="__ltcai_note${PROMPT_COMMAND:+;$PROMPT_COMMAND}""#;

/// Prints the lines that a person adds to the shell. Nothing is installed by itself.
pub fn hook(args: &Args) -> Option<&'static str> {
    match args.positionals.as_slice() {
        [hook, shell] if hook == "hook" && shell == "zsh" => Some(ZSH),
        [hook, shell] if hook == "hook" && shell == "bash" => Some(BASH),
        _ => None,
    }
}

pub async fn run(gateway: &Gateway, args: &Args) -> Result {
    if let Some(hook) = hook(args) {
        println!("{hook}");
        return Ok(());
    }
    if args.positionals != ["terminal"] {
        return Err(usage(format!("usage: {USAGE}")));
    }
    let mut command = String::new();
    std::io::stdin()
        .take(MOST)
        .read_to_string(&mut command)
        .map_err(failure)?;
    let request = gateway.request(Method::POST, "/api/observation/terminal");
    let answer = gateway
        .json(body(request, &json!({"command": command})))
        .await?;
    println!("{}", answer["outcome"].as_str().unwrap_or_default());
    Ok(())
}
