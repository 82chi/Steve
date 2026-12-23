use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    env, fs,
    io::Read,
    path::{Path, PathBuf},
};
use url::Url;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Analysis {
    pub framework: Option<String>,
    pub language: Option<String>,
    pub styling: Option<String>,
    pub package_manager: Option<String>,
    pub scripts: Vec<Script>,
    pub recommended_url: Option<String>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Script {
    pub name: String,
    pub body: String,
    pub command: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Draft {
    pub name: String,
    pub folder: PathBuf,
    pub command: String,
    pub url: String,
    #[serde(default)]
    pub analysis: Option<Analysis>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub startup_timeout_seconds: Option<u64>,
}

fn failure(message: impl std::fmt::Display) -> String {
    message.to_string()
}

pub fn canonical_folder(path: &Path) -> Result<PathBuf, String> {
    if !path.is_absolute() || !path.is_dir() {
        return Err("The selected folder is missing or is not an absolute directory.".into());
    }
    fs::canonicalize(path).map_err(failure)
}

pub fn display_path(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{unc}"));
    }
    text.strip_prefix(r"\\?\")
        .map(PathBuf::from)
        .unwrap_or_else(|| path.to_path_buf())
}

pub fn same_folder(first: &Path, second: &Path) -> bool {
    display_path(first).to_string_lossy().to_lowercase()
        == display_path(second).to_string_lossy().to_lowercase()
}

fn local_file(root: &Path, relative: &str) -> Option<PathBuf> {
    let canonical = fs::canonicalize(root.join(relative)).ok()?;
    (canonical.starts_with(root) && canonical.is_file()).then_some(canonical)
}

fn has(root: &Path, candidates: &[&str]) -> bool {
    candidates
        .iter()
        .any(|name| local_file(root, name).is_some())
}

pub fn inspect(path: &Path) -> Result<Draft, String> {
    let root = canonical_folder(path)?;
    let mut analysis = Analysis::default();
    let folder = display_path(&root);
    let fallback = folder
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| folder.display().to_string());
    let manifest = match local_file(&root, "package.json") {
        Some(file) => match fs::File::open(file).and_then(|file| {
            let mut data = Vec::new();
            file.take(262_145).read_to_end(&mut data)?;
            Ok(data)
        }) {
            Ok(data) if data.len() <= 262_144 => match serde_json::from_slice::<Value>(&data) {
                Ok(value) if value.is_object() => value,
                _ => {
                    analysis
                        .warnings
                        .push("package.json could not be parsed.".into());
                    Value::Null
                }
            },
            _ => {
                analysis
                    .warnings
                    .push("package.json could not be read within the PoC size limit.".into());
                Value::Null
            }
        },
        None => Value::Null,
    };
    let name = manifest["name"]
        .as_str()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(&fallback)
        .to_owned();
    let dep = |name: &str| {
        ["dependencies", "devDependencies", "peerDependencies"]
            .iter()
            .any(|section| manifest[*section].get(name).is_some())
    };
    let mut frameworks = Vec::new();
    let has_nuxt = dep("nuxt")
        || has(
            &root,
            &["nuxt.config.ts", "nuxt.config.js", "nuxt.config.mjs"],
        );
    let has_next = dep("next")
        || has(
            &root,
            &["next.config.ts", "next.config.js", "next.config.mjs"],
        );
    let has_vite = dep("vite")
        || has(
            &root,
            &["vite.config.ts", "vite.config.js", "vite.config.mjs"],
        );
    if has_nuxt {
        frameworks.push("Nuxt");
    }
    if has_next {
        frameworks.push("Next.js");
    }
    if dep("vue") {
        frameworks.push("Vue");
    }
    if dep("react") {
        frameworks.push("React");
    }
    if has_vite {
        frameworks.push("Vite");
    }
    analysis.framework = (!frameworks.is_empty()).then(|| frameworks.join(" / "));

    let ts = has(
        &root,
        &[
            "tsconfig.json",
            "src/main.ts",
            "src/main.tsx",
            "src/index.ts",
            "src/index.tsx",
            "app/page.tsx",
            "src/app/page.tsx",
        ],
    );
    let js = has(
        &root,
        &[
            "jsconfig.json",
            "src/main.js",
            "src/main.jsx",
            "src/index.js",
            "src/index.jsx",
            "app/page.jsx",
            "src/app/page.jsx",
            "server.cjs",
            "server.js",
        ],
    );
    analysis.language = match (ts, js) {
        (true, true) => Some("TypeScript / JavaScript".into()),
        (true, false) => Some("TypeScript".into()),
        (false, true) => Some("JavaScript".into()),
        _ => None,
    };
    if dep("tailwindcss")
        || has(
            &root,
            &[
                "tailwind.config.js",
                "tailwind.config.ts",
                "tailwind.config.cjs",
                "tailwind.config.mjs",
            ],
        )
    {
        analysis.styling = Some("Tailwind CSS".into());
    }

    let mut detected_managers = Vec::new();
    for (manager, markers) in [
        ("npm", &["package-lock.json", "npm-shrinkwrap.json"][..]),
        ("pnpm", &["pnpm-lock.yaml"][..]),
        ("yarn", &["yarn.lock"][..]),
    ] {
        if has(&root, markers) {
            detected_managers.push(manager);
        }
    }
    analysis.package_manager = manifest["packageManager"]
        .as_str()
        .and_then(|field| field.split_once('@'))
        .map(|(manager, _)| manager)
        .filter(|manager| ["npm", "pnpm", "yarn"].contains(manager))
        .or_else(|| {
            if detected_managers.len() == 1 {
                detected_managers.first().copied()
            } else {
                None
            }
        })
        .map(str::to_owned);
    if detected_managers.len() > 1 && analysis.package_manager.is_none() {
        analysis
            .warnings
            .push("Multiple lockfiles were found. Check the package manager.".into());
    }
    if let Some(scripts) = manifest["scripts"].as_object() {
        for (name, value) in scripts.iter().take(100) {
            let Some(body) = value.as_str() else {
                continue;
            };
            let command = analysis
                .package_manager
                .as_deref()
                .map(|manager| format!("{manager} run {name}"))
                .unwrap_or_default();
            analysis.scripts.push(Script {
                name: name.to_owned(),
                body: body.chars().take(300).collect(),
                command,
            });
        }
    }
    let startup = ["dev", "start", "serve"]
        .iter()
        .find_map(|name| analysis.scripts.iter().find(|script| &script.name == name));
    let explicit_port = startup.and_then(|script| suggested_port(&script.body));
    let port = explicit_port.or_else(|| match (has_nuxt, has_next, has_vite) {
        (true, false, _) | (false, true, _) => Some(3000),
        (false, false, true) => Some(5173),
        _ => None,
    });
    analysis.recommended_url = port.map(|port| format!("http://localhost:{port}"));
    let command = startup
        .map(|script| script.command.clone())
        .unwrap_or_default();
    let url = analysis.recommended_url.clone().unwrap_or_default();
    Ok(Draft {
        name,
        folder,
        command,
        url,
        analysis: Some(analysis),
        startup_timeout_seconds: None,
    })
}

fn suggested_port(script: &str) -> Option<u16> {
    let mut tokens = script.split_whitespace();
    while let Some(token) = tokens.next() {
        let candidate = if token == "--port" || token == "-p" {
            tokens.next()
        } else {
            token
                .strip_prefix("--port=")
                .or_else(|| token.strip_prefix("PORT="))
        };
        if let Some(port) = candidate
            .and_then(|value| value.parse::<u16>().ok())
            .filter(|port| *port > 0)
        {
            return Some(port);
        }
    }
    None
}

pub fn local_url(address: &str) -> Result<Url, String> {
    let url = Url::parse(address.trim())
        .map_err(|_| "Enter a local HTTP URL, for example http://localhost:5173.")?;
    if url.scheme() != "http"
        || !matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port() == Some(0)
    {
        return Err(
            "This PoC supports HTTP on localhost, 127.0.0.1 or [::1] without credentials.".into(),
        );
    }
    Ok(url)
}

pub fn node_path() -> Result<PathBuf, String> {
    if let Some(program_files) = env::var_os("ProgramFiles") {
        let path = PathBuf::from(program_files).join("nodejs/node.exe");
        if path.is_file() {
            return Ok(path);
        }
    }
    if let Some(path) = env::var_os("PATH") {
        for dir in env::split_paths(&path).filter(|dir| dir.is_absolute()) {
            let candidate = dir.join("node.exe");
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    Err("node.exe was not found. Install Node.js or add its directory to PATH.".into())
}

pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<String>,
}

fn command_words(value: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut present = false;
    for c in value.chars() {
        if c == '"' {
            quoted = !quoted;
            present = true;
        } else if !quoted && c.is_whitespace() {
            if present {
                words.push(std::mem::take(&mut word));
                present = false;
            }
        } else {
            word.push(c);
            present = true;
        }
    }
    if quoted {
        return Err("Close the double quote in the startup command.".into());
    }
    if present {
        words.push(word);
    }
    Ok(words)
}

pub fn resolve_launch(draft: &Draft) -> Result<Launch, String> {
    let words = command_words(draft.command.trim())?;
    let Some(program) = words.first().map(String::as_str) else {
        return Err("Enter a startup command.".into());
    };
    let node = node_path()?;
    let args = match program {
        "npm"
            if words.len() == 3
                && words[1] == "run"
                && !words[2].starts_with('-')
                && words[2]
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_:".contains(c)) =>
        {
            let cli = node
                .parent()
                .ok_or("Invalid node.exe path.")?
                .join("node_modules/npm/bin/npm-cli.js");
            if !cli.is_file() {
                return Err("The npm CLI beside node.exe was not found. The PoC supports the standard Node.js layout.".into());
            }
            vec![
                cli.to_string_lossy().into_owned(),
                "run".into(),
                words[2].clone(),
            ]
        }
        "node" if words.len() >= 2 && !words[1].starts_with('-') => {
            let root = canonical_folder(&draft.folder)?;
            let script = local_file(&root, &words[1])
                .ok_or("Select a Node script inside this project folder.")?;
            let mut resolved = vec![display_path(&script).to_string_lossy().into_owned()];
            resolved.extend_from_slice(&words[2..]);
            resolved
        }
        _ => {
            return Err(
                "This PoC can execute npm run <script> or node <project script> [arguments]."
                    .into(),
            )
        }
    };
    Ok(Launch {
        program: node,
        args,
    })
}
