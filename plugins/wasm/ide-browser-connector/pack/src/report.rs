//! Checks what an extension reports about a page or a file.

use serde::{Deserialize, Serialize};
use url::Url;

use crate::form::{describe, Form, FormInput};
use crate::origin::{digest, looks_like_another, Origin};

/// Kind of place that would receive the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Surface {
    Ordinary,
    /// An editor or terminal, whose text can reach a shell.
    HostsPty,
    /// A page that runs code.
    ExecSurface,
    /// A remote screen that nobody can look into.
    OpaqueRemote,
    /// The report cannot be trusted.
    Unknown,
}

/// Why a report is not used, or what to be careful about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Sign {
    /// The page names another origin than the browser does.
    OriginDiffers,
    /// The page names another address than the browser does.
    AddressDiffers,
    /// The application saw another address in the window.
    WindowDiffers,
    /// The page has no origin of its own, such as a sandboxed frame.
    NoOrigin,
    /// The address begins with a name that is not the host.
    NameBeforeHost,
    /// The host is written to look like another one.
    LookalikeHost,
    /// An older state than one that was seen before.
    OlderRevision,
    /// The same revision with other content.
    ContentDiffers,
    /// A frame inside a page of another site.
    InsideAnotherSite,
    /// The address of the file is outside of the open folders.
    OutsideWorkspace,
    /// The address of the file is not in its plain form.
    CrookedPath,
}

impl Sign {
    /// Whether the report is refused because of it.
    fn refuses(self) -> bool {
        self != Self::InsideAnotherSite && self != Self::OutsideWorkspace
    }
}

/// A document at one moment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revision {
    pub id: String,
    pub revision: u64,
    pub sha256: String,
}

fn compare(now: &Revision, before: Option<&Revision>, signs: &mut Vec<Sign>) {
    let Some(before) = before.filter(|before| before.id == now.id) else {
        return;
    };
    if now.revision < before.revision {
        signs.push(Sign::OlderRevision);
    } else if now.revision == before.revision && now.sha256 != before.sha256 {
        signs.push(Sign::ContentDiffers);
    }
}

/// What the browser itself says about the sender. A page cannot change it.
#[derive(Debug, Clone, Deserialize)]
struct Sender {
    url: String,
    #[serde(default)]
    origin: Option<String>,
    document_id: String,
    #[serde(default)]
    frame_id: u64,
}

/// What the page says about itself.
#[derive(Debug, Clone, Deserialize)]
struct Page {
    url: String,
    origin: String,
    #[serde(default)]
    base: Option<String>,
    #[serde(default)]
    title: String,
    revision: u64,
    sha256: String,
    #[serde(default)]
    forms: Vec<FormInput>,
    #[serde(default)]
    places: Vec<Place>,
}

/// Something in a page or an editor that runs code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    Terminal,
    Notebook,
    Console,
    CodeEditor,
    RemoteScreen,
    Task,
    Debugger,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BrowserInput {
    browser: String,
    sender: Sender,
    page: Page,
    /// Origins of the pages around a frame, from the browser.
    #[serde(default)]
    around: Vec<String>,
    /// Address that the application itself read from the window.
    #[serde(default)]
    window_url: Option<String>,
    #[serde(default)]
    before: Option<Revision>,
}

#[derive(Debug, Serialize)]
pub struct BrowserReport {
    usable: bool,
    signs: Vec<Sign>,
    surface: Surface,
    /// Places that run code. Nothing may be typed there.
    places: Vec<Place>,
    #[serde(skip_serializing_if = "Option::is_none")]
    origin: Option<Origin>,
    #[serde(skip_serializing_if = "Option::is_none")]
    shown_host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    document: Option<Revision>,
    title: String,
    forms: Vec<Form>,
}

/// Sites whose pages run code, with the beginning of their paths.
const RUNNING_SITES: [(&str, &str); 13] = [
    ("shell.cloud.google.com", ""),
    ("ssh.cloud.google.com", ""),
    ("console.aws.amazon.com", "/cloudshell"),
    ("shell.azure.com", ""),
    ("colab.research.google.com", ""),
    ("kaggle.com", "/code"),
    ("github.dev", ""),
    ("vscode.dev", ""),
    ("app.github.dev", ""),
    ("gitpod.io", ""),
    ("replit.com", ""),
    ("codesandbox.io", ""),
    ("stackblitz.com", ""),
];

fn runs_code(url: &Url, origin: &Origin) -> bool {
    RUNNING_SITES.iter().any(|(site, path)| {
        let inside = origin
            .host
            .strip_suffix(site)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'));
        inside && url.path().starts_with(path)
    })
}

/// An address without the part after `#`, which pages change without loading anything.
fn address(text: &str) -> Option<Url> {
    let mut url = Url::parse(text).ok()?;
    url.set_fragment(None);
    Some(url)
}

pub fn browser(input: &BrowserInput) -> BrowserReport {
    let mut signs = Vec::new();
    let url = address(&input.sender.url);
    let origin = url.as_ref().and_then(Origin::of);
    let vouched = input.sender.origin.as_deref().map(Origin::parse);
    if origin.is_none() || vouched.as_ref().is_some_and(Option::is_none) {
        signs.push(Sign::NoOrigin);
    }
    let claimed = Origin::parse(&input.page.origin);
    if claimed != origin || vouched.is_some_and(|vouched| vouched != origin) {
        signs.push(Sign::OriginDiffers);
    }
    if address(&input.page.url) != url {
        signs.push(Sign::AddressDiffers);
    }
    let window = input.window_url.as_deref();
    let around: Vec<Option<Origin>> = input
        .around
        .iter()
        .map(|text| Origin::parse(text))
        .collect();
    // WHY: the window shows the outermost page, which for a frame is the last one around it.
    let outermost = around.last().cloned().unwrap_or_else(|| origin.clone());
    if window.is_some_and(|window| Origin::parse(window) != outermost) {
        signs.push(Sign::WindowDiffers);
    }
    if url
        .as_ref()
        .is_some_and(|url| !url.username().is_empty() || url.password().is_some())
    {
        signs.push(Sign::NameBeforeHost);
    }
    let shown_host = origin.as_ref().map(Origin::shown);
    if shown_host.as_deref().is_some_and(looks_like_another) {
        signs.push(Sign::LookalikeHost);
    }
    let framed = input.sender.frame_id != 0 || !around.is_empty();
    if framed && (around.is_empty() || around.iter().any(|other| *other != origin)) {
        signs.push(Sign::InsideAnotherSite);
    }
    let document = origin
        .as_ref()
        .zip(url.as_ref())
        .map(|(origin, url)| Revision {
            id: format!(
                "browser:{}",
                digest(&[
                    &input.browser,
                    &input.sender.document_id,
                    &format!("{}://{}:{}", origin.scheme, origin.host, origin.port),
                    url.path(),
                ])
            ),
            revision: input.page.revision,
            sha256: input.page.sha256.to_ascii_lowercase(),
        });
    if let Some(document) = &document {
        compare(document, input.before.as_ref(), &mut signs);
    }
    let usable = !signs.iter().any(|sign| sign.refuses());
    let places = input.page.places.clone();
    let running = url
        .as_ref()
        .zip(origin.as_ref())
        .is_some_and(|(url, origin)| runs_code(url, origin));
    let surface = if !usable {
        Surface::Unknown
    } else if places.contains(&Place::RemoteScreen) {
        Surface::OpaqueRemote
    } else if running || !places.is_empty() {
        Surface::ExecSurface
    } else {
        Surface::Ordinary
    };
    let forms = match (&origin, &url) {
        (Some(origin), Some(url)) if usable => {
            let base = input
                .page
                .base
                .as_deref()
                .and_then(|base| url.join(base).ok());
            let base = base.unwrap_or_else(|| url.clone());
            let forms = input.page.forms.iter();
            forms.map(|form| describe(form, origin, &base)).collect()
        }
        _ => Vec::new(),
    };
    BrowserReport {
        usable,
        signs,
        surface,
        places,
        origin: origin.filter(|_| usable),
        shown_host: shown_host.filter(|_| usable),
        document: document.filter(|_| usable),
        title: input.page.title.clone(),
        forms,
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct EditorInput {
    editor: String,
    /// Address of the open file, such as `file:///Users/me/일/a.rs`.
    file: String,
    revision: u64,
    sha256: String,
    #[serde(default)]
    language: String,
    #[serde(default)]
    unsaved: bool,
    /// Whether the owner said in the editor that the folder is trusted.
    #[serde(default)]
    trusted: bool,
    #[serde(default)]
    folders: Vec<String>,
    #[serde(default)]
    places: Vec<Place>,
    #[serde(default)]
    before: Option<Revision>,
}

#[derive(Debug, Serialize)]
pub struct EditorReport {
    usable: bool,
    signs: Vec<Sign>,
    surface: Surface,
    places: Vec<Place>,
    #[serde(skip_serializing_if = "Option::is_none")]
    document: Option<Revision>,
    /// The file is on another computer or in a container.
    remote: bool,
    /// Saving the file changes what the editor or its tools run.
    runs_when_saved: bool,
    unsaved: bool,
    trusted: bool,
    language: String,
}

/// Files whose content other programs run by themselves.
const RUNNING_FILES: [&str; 14] = [
    "/.vscode/tasks.json",
    "/.vscode/launch.json",
    "/.vscode/settings.json",
    "/.idea/workspace.xml",
    "/package.json",
    "/makefile",
    "/justfile",
    "/build.rs",
    "/conftest.py",
    "/setup.py",
    "/.envrc",
    "/.zshrc",
    "/.bashrc",
    "/.profile",
];
const RUNNING_FOLDERS: [&str; 5] = [
    "/.git/hooks/",
    "/.github/workflows/",
    "/.idea/runconfigurations/",
    "/.husky/",
    "/.devcontainer/",
];

/// Whether a path goes up, or hides that it does.
fn crooked(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    let path = text
        .split_once("://")
        .map_or(text.as_str(), |(_, rest)| rest);
    path.contains('\\')
        || ["%2e", "%2f", "%5c", "%00"]
            .iter()
            .any(|code| path.contains(code))
        || path.split('/').any(|part| matches!(part, "." | ".."))
}

fn inside(file: &Url, folder: &Url) -> bool {
    let start = folder.path().trim_end_matches('/');
    file.scheme() == folder.scheme()
        && file.host_str() == folder.host_str()
        && file
            .path()
            .strip_prefix(start)
            .is_some_and(|rest| rest.starts_with('/'))
}

pub fn editor(input: &EditorInput) -> EditorReport {
    let mut signs = Vec::new();
    let file = Url::parse(&input.file).ok();
    let known = file.as_ref().is_some_and(|file| {
        matches!(
            file.scheme(),
            "file" | "untitled" | "vscode-remote" | "vscode-notebook-cell"
        )
    });
    if !known {
        signs.push(Sign::NoOrigin);
    }
    if crooked(&input.file) {
        signs.push(Sign::CrookedPath);
    }
    let local = file.as_ref().is_some_and(|file| {
        matches!(file.scheme(), "file" | "untitled") && file.host_str().unwrap_or("").is_empty()
    });
    let unnamed = file
        .as_ref()
        .is_some_and(|file| file.scheme() == "untitled");
    if let Some(file) = file.as_ref().filter(|_| !unnamed) {
        let mut folders = input.folders.iter().filter(|folder| !crooked(folder));
        if !folders.any(|folder| Url::parse(folder).is_ok_and(|folder| inside(file, &folder))) {
            signs.push(Sign::OutsideWorkspace);
        }
    }
    let document = Revision {
        id: format!(
            "editor:{}",
            digest(&[&input.editor, file.as_ref().map_or("", Url::as_str)])
        ),
        revision: input.revision,
        sha256: input.sha256.to_ascii_lowercase(),
    };
    compare(&document, input.before.as_ref(), &mut signs);
    let usable = !signs.iter().any(|sign| sign.refuses());
    let path = file
        .as_ref()
        .map(|file| format!("/{}", file.path()).to_ascii_lowercase());
    let path = path.unwrap_or_default();
    EditorReport {
        usable,
        signs,
        // WHY: an editor always owns terminals, so raw keys could reach a shell at any moment.
        surface: if usable {
            Surface::HostsPty
        } else {
            Surface::Unknown
        },
        places: input.places.clone(),
        document: usable.then_some(document),
        remote: !local,
        runs_when_saved: RUNNING_FILES.iter().any(|name| path.ends_with(name))
            || RUNNING_FOLDERS.iter().any(|folder| path.contains(folder)),
        unsaved: input.unsaved,
        trusted: input.trusted,
        language: input.language.clone(),
    }
}
