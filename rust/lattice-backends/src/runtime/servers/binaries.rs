use super::*;

fn executable_names(name: &str) -> Vec<String> {
    if cfg!(windows) && Path::new(name).extension().is_none() {
        vec![
            format!("{name}.exe"),
            format!("{name}.cmd"),
            name.to_string(),
        ]
    } else {
        vec![name.to_string()]
    }
}

pub fn find_on_path(name: &str, path_var: Option<&str>) -> Option<PathBuf> {
    let path_var = path_var?;
    std::env::split_paths(path_var)
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| {
            executable_names(name)
                .into_iter()
                .map(move |file| dir.join(file))
        })
        .find(|candidate| candidate.is_file())
}

fn windows_candidates(binary: &str, env: EnvLookup<'_>) -> Vec<PathBuf> {
    let local = env("LOCALAPPDATA").filter(|value| !value.is_empty());
    let program_files = env("ProgramFiles").unwrap_or_else(|| r"C:\Program Files".into());
    let mut out = Vec::new();
    match binary {
        "ollama" => {
            if let Some(local) = &local {
                out.push(
                    Path::new(local)
                        .join("Programs")
                        .join("Ollama")
                        .join("ollama.exe"),
                );
            }
            out.push(Path::new(&program_files).join("Ollama").join("ollama.exe"));
        }
        "lms" => {
            let tail = ["resources", "app", ".webpack", "lms.exe"];
            if let Some(local) = &local {
                out.push(tail.iter().fold(
                    Path::new(local).join("Programs").join("LM Studio"),
                    |acc, part| acc.join(part),
                ));
            }
            out.push(
                tail.iter()
                    .fold(Path::new(&program_files).join("LM Studio"), |acc, part| {
                        acc.join(part)
                    }),
            );
        }
        "llama-server" => {
            if let Some(local) = &local {
                out.push(
                    Path::new(local)
                        .join("Microsoft")
                        .join("WinGet")
                        .join("Links")
                        .join("llama-server.exe"),
                );
            }
        }
        _ => {}
    }
    out
}

pub struct Binaries<'a> {
    pub home: &'a Path,
    pub env: EnvLookup<'a>,
}

impl Binaries<'_> {
    pub(super) fn local(&self, name: &str) -> Option<PathBuf> {
        find_on_path(name, (self.env)("PATH").as_deref()).or_else(|| {
            cfg!(windows)
                .then(|| windows_candidates(name, self.env))
                .unwrap_or_default()
                .into_iter()
                .find(|candidate| candidate.is_file())
        })
    }

    fn first_existing(candidates: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
        candidates.into_iter().find(|candidate| candidate.is_file())
    }

    pub fn ollama(&self) -> Option<PathBuf> {
        self.local("ollama")
    }

    pub fn lms(&self) -> Option<PathBuf> {
        self.local("lms").or_else(|| {
            Self::first_existing([PathBuf::from(
                "/Applications/LM Studio.app/Contents/Resources/app/.webpack/lms",
            )])
        })
    }

    pub fn native_enabled(&self) -> bool {
        lattice_ipc_proto::engine::native_engine_flag(
            (self.env)(lattice_ipc_proto::engine::NATIVE_ENGINE_ENV).as_deref(),
        )
    }
    pub fn native_engine(&self) -> Option<PathBuf> {
        if !cfg!(unix) {
            return None;
        }
        std::env::current_exe()
            .ok()
            .map(|exe| exe.with_file_name("lattice-engine"))
            .filter(|path| path.is_file())
            .or_else(|| self.local("lattice-engine"))
    }

    pub fn llama_server(&self) -> Option<PathBuf> {
        self.llama_server_source().map(|source| match source {
            LlamaBinary::Pinned(candidate) => candidate.binary,
            LlamaBinary::External(path) => path,
        })
    }

    pub fn vllm(&self) -> Option<PathBuf> {
        self.local("vllm").or_else(|| {
            Self::first_existing([self.home.join(".venv-vllm-metal").join("bin").join("vllm")])
        })
    }

    pub fn vllm_metal_python(&self) -> Option<PathBuf> {
        Self::first_existing([self
            .home
            .join(".venv-vllm-metal")
            .join("bin")
            .join("python")])
    }

    pub fn omlx(&self) -> Option<PathBuf> {
        self.local("omlx").or_else(|| {
            Self::first_existing([
                PathBuf::from("/opt/homebrew/bin/omlx"),
                PathBuf::from("/opt/homebrew/opt/omlx/bin/omlx"),
                self.home.join(".omlx").join("bin").join("omlx"),
            ])
        })
    }

    pub fn installed(&self, engine: &str, mlx_runtime_ready: bool) -> bool {
        match engine {
            "local_mlx" => mlx_runtime_ready,
            "omlx" => self.omlx().is_some(),
            "ollama" => self.ollama().is_some(),
            "vllm" => self.vllm_metal_python().is_some() || self.vllm().is_some(),
            "lmstudio" => self.lms().is_some() || Path::new("/Applications/LM Studio.app").exists(),
            "lattice-engine" => self.native_engine().is_some(),
            "llamacpp" if self.native_enabled() => self.native_engine().is_some(),
            "llamacpp" => self.llama_server().is_some(),
            "openai" | "openrouter" | "groq" | "together" | "xai" => true,
            _ => false,
        }
    }
}
