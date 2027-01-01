//! The commands about scripts: `init`, `check`, `apply`, `preview`, `rollback`, `eval`, `mode`,
//! `hud`, `logs` and `api`. `check` and `init` work alone; the rest ask the daemon.

use std::{
    collections::BTreeMap,
    fmt::Display,
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    sync::Arc,
    thread,
    time::{Duration, SystemTime},
};

use anyhow::{Context, Result};
use handos::{
    packages::Manifest, paths, project::Project, settings::Settings, yaml_edit::write_keeping,
};
use handos_model::{Ids, Snapshot, snapshot::OutputView};
use handos_script::{
    Bundle, Checked, LoadError, Notice, Options, Runtime, World, bundle::USER, std_lib,
};
use handos_services::HostServices;
use serde_json::{Value, json};

use crate::client::{Client, ClientError};

/// Exit codes of the CLI spec beyond 0, 1, 2 (usage) and 3 (daemon not running).
pub const CHECK_FAILED: u8 = 4;
pub const APPLY_FAILED: u8 = 5;
pub const DENIED: u8 = 6;

/// Error codes of the control socket for scripts.
const LOAD_ERROR: i64 = -32001;
const EVAL_ERROR: i64 = -32002;
const EVAL_OFF: i64 = -32003;

/// Loading a generation may start providers and compile a lot.
const APPLY_TIMEOUT: Duration = Duration::from_secs(30);
/// How often `apply --watch` looks at the files.
const WATCH_EVERY: Duration = Duration::from_millis(300);
/// How often a following command collects what the daemon sent.
const FOLLOW_EVERY: Duration = Duration::from_millis(200);
const MAX_WATCH_DEPTH: usize = 8;

/// The settings file `handos init` writes. Everything is commented out, so it changes nothing.
const SETTINGS_TEMPLATE: &str = "\
# handOs settings. Every key is optional; what is commented out shows the default or an example.
# After a change, run `handos apply`.

# pointer:
#   hand: right          # right or left
#   scroll_gain: 1.0
# clutch:
#   wake: both           # gesture, hotkey or both
# tracker:
#   command: [handos-tracker]   # handos-tracker-mp is the one in Python
#   camera: /dev/video0
# permissions:           # ceilings for every script, yours included
#   process_spawn: false
# limits:
#   vm_memory_mib: 64
#   turn_soft_ms: 2
#   turn_hard_ms: 50
# audio:
#   max_seconds: 60
#   sound: true
# control:
#   eval: true           # allows `handos eval`
# providers:
#   stt: { command: [handos-provider-whisper, --model, base] }
# packages:              # `handos pkg add` writes these
#   voice-notes: { source: 'https://example.com/voice-notes', allow: [audio.record] }
";

/// `handos` must not be named as a global here: that would make its type `any`.
const LUAURC: &str = "{\n  \"languageMode\": \"strict\"\n}\n";

const EDITOR_SETTINGS: &str = "{\n  \"luau-lsp.platform.type\": \"standard\",\n  \
     \"luau-lsp.types.definitionFiles\": { \"@handos\": \"types/handos.d.luau\" }\n}\n";

/// Writes a line to stdout. False when nobody reads it any more (`handos logs | head`).
pub fn out(text: impl Display) -> bool {
    writeln!(io::stdout(), "{text}").is_ok()
}

/// Text that came from a script, a package or a server, without what would steer the terminal.
pub fn clean(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_control() && c != '\n' && c != '\t' {
                '?'
            } else {
                c
            }
        })
        .collect()
}

// ---- init ----

pub fn init(config: &Path, force: bool) -> Result<ExitCode> {
    let config = std::path::absolute(config)?;
    let dir = config
        .parent()
        .context("the settings file needs a folder")?;
    let files = [
        (dir.join("init.luau"), std_lib::STARTER),
        (config.clone(), SETTINGS_TEMPLATE),
        (dir.join("types/handos.d.luau"), std_lib::TYPES),
        (dir.join(".luaurc"), LUAURC),
        (dir.join(".vscode/settings.json"), EDITOR_SETTINGS),
    ];
    for (path, contents) in files {
        let written = if force {
            write_keeping(&path, contents)
        } else {
            paths::write_new(&path, contents)
        };
        match written {
            Ok(()) => out(format_args!("wrote {}", path.display())),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => out(format_args!(
                "kept  {} (--force replaces it)",
                path.display()
            )),
            Err(err) => return Err(err).with_context(|| format!("write {}", path.display())),
        };
    }
    out(format_args!(
        "\nNext: edit {}, then `handos check` and, with the daemon running, `handos apply`.\n\
         Editors other than VS Code: point luau-lsp's definition files at types/handos.d.luau.",
        dir.join("init.luau").display()
    ));
    Ok(ExitCode::SUCCESS)
}

// ---- check ----

/// Scripts that load.
pub struct Loaded {
    pub project: Project,
    pub settings: Settings,
    pub bundle: Bundle,
    pub checked: Checked,
}

/// Loads what `apply` would load, without a daemon and without touching the user's data. The
/// error is what to print.
pub fn load(config: &Path, path: Option<&Path>) -> Result<Loaded, String> {
    try_load(config, path).map_err(|message| clean(&message))
}

fn try_load(config: &Path, path: Option<&Path>) -> Result<Loaded, String> {
    let settings = Settings::load(config).map_err(|err| err.to_string())?;
    let project = Project::open(config).map_err(|err| format!("{err:#}"))?;
    let bundle = project
        .bundle(&settings, path)
        .map_err(|err| err.to_string())?;
    let scratch = tempfile::tempdir().map_err(|err| format!("temporary directory: {err}"))?;
    let mut services = settings.services(&project.paths);
    services.store_dir = scratch.path().join("store");
    services.blob_dir = scratch.path().join("blobs");
    services.sound = false;
    // Some screen has to be there for scripts that look at the outputs while they load.
    let world = World::default();
    world.publish(Snapshot {
        outputs: vec![OutputView {
            name: "check".into(),
            rect: [0.0, 0.0, 1920.0, 1080.0],
            primary: true,
        }],
        ..Snapshot::default()
    });
    let runtime = Runtime::new(
        Options {
            services: Arc::new(HostServices::new(services)),
            ids: Ids::default(),
            world,
            limits: settings.limits(),
            ceilings: settings.ceilings(),
            features: Vec::new(),
            config: settings.script_config(),
            allow_eval: false,
        },
        Arc::new(|| {}),
    );
    let checked = runtime.check(&bundle, 0).map_err(|err| load_error(&err))?;
    Ok(Loaded {
        project,
        settings,
        bundle,
        checked,
    })
}

/// `init.luau:12: message`, then the traceback.
fn load_error(error: &LoadError) -> String {
    let mut text = error.message.clone();
    if !error.package.is_empty() && error.package != USER && !text.contains(".luau:") {
        text = format!("{}: {text}", error.package);
    }
    with_traceback(text, &error.traceback)
}

fn with_traceback(mut message: String, traceback: &str) -> String {
    if !traceback.is_empty() {
        message.push('\n');
        message.push_str(traceback);
    }
    clean(&message)
}

/// One line per package: what it declares and what it was not given.
pub fn describe(loaded: &Loaded) -> Vec<String> {
    let report = &loaded.checked.report;
    let others: Vec<String> = loaded
        .bundle
        .packages
        .iter()
        .filter(|package| package.name != USER)
        .map(|package| format!("{}/", package.name))
        .collect();
    let mut lines = Vec::new();
    for package in &loaded.bundle.packages {
        let name = &package.name;
        // A binding knows where it was made: `voice-notes/init.luau:3`, or `init.luau:3`.
        let own = report.bindings.iter().filter(|binding| {
            if name == USER {
                !others.iter().any(|other| binding.place.starts_with(other))
            } else {
                binding.place.starts_with(&format!("{name}/"))
            }
        });
        let (mut bindings, mut flows, mut modes) = (0, Vec::new(), Vec::new());
        for binding in own {
            bindings += 1;
            if let Some(flow) = &binding.flow
                && !flows.contains(flow)
            {
                flows.push(flow.clone());
            }
            if !modes.contains(&binding.mode) {
                modes.push(binding.mode.clone());
            }
        }
        let mut line = format!(
            "{name}: {}, {}",
            count(bindings, "binding"),
            count(flows.len(), "flow")
        );
        if !flows.is_empty() {
            line.push_str(&format!(" ({})", flows.join(", ")));
        }
        if !modes.is_empty() {
            line.push_str(&format!(", modes: {}", modes.join(", ")));
        }
        let missing = not_granted(loaded, name);
        if !missing.is_empty() {
            line.push_str(&format!("; not granted: {}", missing.join(", ")));
        }
        if let Some(found) = report.packages.iter().find(|p| p.name == *name)
            && !found.denied.is_empty()
        {
            line.push_str(&format!("; refused: {}", found.denied.join(", ")));
        }
        lines.push(clean(&line));
    }
    for (name, package) in &loaded.settings.packages {
        if !package.enabled {
            lines.push(format!("{name}: disabled"));
        }
    }
    lines.push(format!(
        "{}, {} KiB of {} KiB used",
        count(report.items, "item"),
        report.memory_kib,
        report.memory_limit_kib
    ));
    lines
}

fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// What a package asks for and `allow` does not give it.
fn not_granted(loaded: &Loaded, name: &str) -> Vec<String> {
    let Some(listed) = loaded.settings.package(name) else {
        return Vec::new();
    };
    Manifest::installed(name, &loaded.project.package_dir(name))
        .map(|manifest| {
            manifest
                .capabilities
                .into_iter()
                .filter(|cap| !listed.allow.contains(cap))
                .collect()
        })
        .unwrap_or_default()
}

/// What `luau-lsp analyze` says about the user's scripts, when it is installed and unhappy.
fn type_errors(bundle: &Bundle) -> Option<String> {
    let analyzer = paths::which("luau-lsp")?;
    let user = bundle.packages.iter().find(|p| p.name == USER)?;
    // The built-in starter is not a file.
    let files: Vec<&String> = user
        .files
        .keys()
        .filter(|file| user.root.join(file).is_file())
        .collect();
    if files.is_empty() {
        return None;
    }
    let run = || -> io::Result<Option<String>> {
        let scratch = tempfile::tempdir()?;
        let types = scratch.path().join("handos.d.luau");
        fs::write(&types, std_lib::TYPES)?;
        let mut definitions = std::ffi::OsString::from("--definitions=@handos=");
        definitions.push(&types);
        // An `init.luau` stands for its folder, so it does not look for the file next to it.
        let luaurc = user.root.join(".luaurc");
        let luaurc = luaurc.is_file().then_some("--base-luaurc=.luaurc");
        let found = Command::new(analyzer)
            .args(["analyze", "--platform=standard"])
            .args(luaurc)
            .arg(definitions)
            .args(&files)
            .current_dir(&user.root)
            .stdin(Stdio::null())
            .output()?;
        if found.status.success() {
            return Ok(None);
        }
        let mut text = String::from_utf8_lossy(&found.stdout).into_owned();
        text.push_str(&String::from_utf8_lossy(&found.stderr));
        Ok(Some(clean(text.trim_end())))
    };
    run().unwrap_or_else(|err| {
        tracing::warn!("cannot run luau-lsp: {err}");
        None
    })
}

pub fn check(config: &Path, path: Option<&Path>) -> Result<ExitCode> {
    let loaded = match load(config, path) {
        Ok(loaded) => loaded,
        Err(message) => {
            eprintln!("{message}");
            return Ok(ExitCode::from(CHECK_FAILED));
        }
    };
    for notice in &loaded.checked.notices {
        match notice {
            Notice::Log { package, text, .. } => {
                out(clean(&format!("{package} printed: {text}")));
            }
            Notice::Error {
                message, traceback, ..
            } => eprintln!("{}", with_traceback(message.clone(), traceback)),
            _ => {}
        }
    }
    for line in describe(&loaded) {
        out(line);
    }
    if let Some(found) = type_errors(&loaded.bundle) {
        eprintln!("{found}");
        return Ok(ExitCode::from(CHECK_FAILED));
    }
    out("ok");
    Ok(ExitCode::SUCCESS)
}

// ---- apply ----

/// `{}`, or the absolute path the daemon should load instead of the user's directory.
fn path_params(path: Option<&Path>) -> Result<Value> {
    Ok(match path {
        Some(path) => json!({ "path": path.to_str().context("the path must be UTF-8")? }),
        None => json!({}),
    })
}

/// Turns what the daemon refused into a message and an exit code.
fn refused(error: ClientError) -> Result<ExitCode> {
    let ClientError::Rpc {
        code,
        message,
        data,
    } = &error
    else {
        return Err(error.into());
    };
    let exit = match *code {
        LOAD_ERROR => {
            let field = |name: &str| data.as_ref().and_then(|d| d[name].as_str()).unwrap_or("");
            let load = LoadError {
                package: field("package").to_owned(),
                message: match field("message") {
                    "" => message.clone(),
                    detail => detail.to_owned(),
                },
                traceback: field("traceback").to_owned(),
            };
            eprintln!("{}", load_error(&load));
            eprintln!("handos: the scripts did not load; the previous ones keep running");
            APPLY_FAILED
        }
        EVAL_ERROR => {
            eprintln!("{}", clean(message));
            if message.contains("capability_denied") {
                DENIED
            } else {
                1
            }
        }
        EVAL_OFF => {
            eprintln!("handos: {}", clean(message));
            1
        }
        _ => return Err(error.into()),
    };
    Ok(ExitCode::from(exit))
}

fn apply_once(config: &Path, path: Option<&Path>) -> Result<ExitCode> {
    let loaded = match load(config, path) {
        Ok(loaded) => loaded,
        Err(message) => {
            eprintln!("{message}");
            return Ok(ExitCode::from(CHECK_FAILED));
        }
    };
    // Loading is what decides whether scripts run, so type mistakes only warn here.
    if let Some(found) = type_errors(&loaded.bundle) {
        eprintln!("{found}");
    }
    let mut client = Client::connect()?;
    match client.call_with_timeout("scripts.apply", path_params(path)?, APPLY_TIMEOUT) {
        Ok(result) => {
            let packages: Vec<&str> = result["packages"]
                .as_array()
                .map(|list| list.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            out(clean(&format!(
                "applied generation {}: {}",
                result["generation"],
                packages.join(", ")
            )));
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => refused(err),
    }
}

pub fn apply(config: &Path, path: Option<&Path>, watch: bool) -> Result<ExitCode> {
    let path = path.map(std::path::absolute).transpose()?;
    let path = path.as_deref();
    if !watch {
        return apply_once(config, path);
    }
    // Looked at before applying, so that a save during the first apply is not missed.
    let mut seen = watched(config, path);
    // A daemon that is not there at all ends the command; later failures are only printed.
    let _ = apply_once(config, path)?;
    eprintln!("handos: watching for changes; Ctrl-C stops");
    let mut changed = false;
    loop {
        thread::sleep(WATCH_EVERY);
        let now = watched(config, path);
        if now != seen {
            // Editors write in several steps: wait until the files stay the same.
            seen = now;
            changed = true;
        } else if changed {
            changed = false;
            if let Err(err) = apply_once(config, path) {
                eprintln!("handos: {err:#}");
            }
        }
    }
}

type Watched = BTreeMap<PathBuf, (Option<SystemTime>, u64)>;

/// Modification time and size of every file a generation is made of.
fn watched(config: &Path, path: Option<&Path>) -> Watched {
    let mut files = Watched::new();
    note(config, &mut files);
    let user = match path {
        Some(path) => path.to_owned(),
        None => config.parent().unwrap_or(Path::new(".")).to_owned(),
    };
    let (entry, root) = if user.is_dir() {
        (user.join("init.luau"), user)
    } else {
        let root = user.parent().unwrap_or(Path::new(".")).to_owned();
        (user, root)
    };
    note(&entry, &mut files);
    walk(&root.join("modules"), 0, &mut files);
    if let (Ok(settings), Ok(project)) = (Settings::load(config), Project::open(config)) {
        for (name, package) in &settings.packages {
            if package.enabled {
                walk(&project.package_dir(name), 0, &mut files);
            }
        }
    }
    files
}

fn note(path: &Path, files: &mut Watched) {
    if let Ok(details) = fs::metadata(path) {
        files.insert(path.to_owned(), (details.modified().ok(), details.len()));
    }
}

fn walk(dir: &Path, depth: usize, files: &mut Watched) {
    if depth > MAX_WATCH_DEPTH {
        return;
    }
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            walk(&path, depth + 1, files);
        } else if path.extension().is_some_and(|ext| ext == "luau")
            || entry.file_name() == "package.yaml"
        {
            note(&path, files);
        }
    }
}

// ---- preview, logs and following ----

/// One line of the log, as `logs.get` returns it and `script.log` sends it. Times are UTC.
fn log_line(line: &Value) -> String {
    let text = |name: &str| line[name].as_str().unwrap_or("");
    let time = line["t"].as_f64().map_or_else(String::new, |t| {
        let day = (t.max(0.0) as u64) % 86_400;
        format!("{:02}:{:02}:{:02}Z ", day / 3600, day / 60 % 60, day % 60)
    });
    clean(&format!(
        "{time}{:5} {}: {}",
        text("level"),
        text("package"),
        text("text")
    ))
}

/// Prints a notification; false when stdout is gone.
fn print_note(method: &str, params: &Value) -> bool {
    let text = |name: &str| params[name].as_str().unwrap_or("");
    match method {
        "script.log" => out(log_line(params)),
        "script.error" => out(with_traceback(
            format!("error {}: {}", text("package"), text("message")),
            text("traceback"),
        )),
        _ => true,
    }
}

/// Prints notifications until stdout or the daemon goes away. The client only reads while it
/// waits for a reply, so this keeps asking something cheap.
fn follow(client: &mut Client) -> Result<ExitCode> {
    let mut reading = true;
    while reading {
        client.call_streaming(
            "mode.get",
            json!({}),
            Duration::from_secs(5),
            |method, params| reading &= print_note(method, params),
        )?;
        thread::sleep(FOLLOW_EVERY);
    }
    Ok(ExitCode::SUCCESS)
}

fn subscribe(client: &mut Client) -> Result<(), ClientError> {
    client.call(
        "subscribe",
        json!({ "topics": ["script.log", "script.error"] }),
    )?;
    Ok(())
}

pub fn preview(path: Option<&Path>, stop: bool) -> Result<ExitCode> {
    let path = path.map(std::path::absolute).transpose()?;
    let mut client = Client::connect()?;
    if stop {
        client.call_with_timeout("scripts.preview", json!({ "stop": true }), APPLY_TIMEOUT)?;
        out("preview stopped");
        return Ok(ExitCode::SUCCESS);
    }
    subscribe(&mut client)?;
    let show = |method: &str, params: &Value| {
        print_note(method, params);
    };
    let started = client.call_streaming(
        "scripts.preview",
        path_params(path.as_deref())?,
        APPLY_TIMEOUT,
        show,
    );
    match started {
        Ok(result) => {
            out(clean(&format!(
                "previewing generation {}: desktop actions are only announced. Ctrl-C brings the \
                 applied scripts back.",
                result["generation"]
            )));
            let mode =
                client.call_streaming("mode.get", json!({}), Duration::from_secs(5), show)?;
            if mode["mode"] == "sleep" {
                out("handOs is asleep. Wake it with your palm or with `handos mode default`.");
            }
            follow(&mut client)
        }
        Err(err) => refused(err),
    }
}

pub fn logs(follow_after: bool, lines: u32) -> Result<ExitCode> {
    let mut client = Client::connect()?;
    if follow_after {
        // Subscribed first, so that nothing is lost between the history and what follows.
        subscribe(&mut client)?;
    }
    let mut early = Vec::new();
    let result = client.call_streaming(
        "logs.get",
        json!({ "lines": lines }),
        Duration::from_secs(5),
        |method, params| early.push((method.to_owned(), params.clone())),
    )?;
    let history = result["lines"].as_array().cloned().unwrap_or_default();
    for line in &history {
        if !out(log_line(line)) {
            return Ok(ExitCode::SUCCESS);
        }
    }
    if !follow_after {
        return Ok(ExitCode::SUCCESS);
    }
    for (method, params) in early {
        // The log and the message do not carry quite the same time.
        let same = |line: &Value| {
            ["level", "package", "text"]
                .iter()
                .all(|name| line[name] == params[name])
        };
        let printed = method == "script.log" && history.iter().any(same);
        if !printed && !print_note(&method, &params) {
            return Ok(ExitCode::SUCCESS);
        }
    }
    follow(&mut client)
}

// ---- the rest of what the daemon does with scripts ----

pub fn rollback() -> Result<ExitCode> {
    let mut client = Client::connect()?;
    match client.call_with_timeout("scripts.rollback", json!({}), APPLY_TIMEOUT) {
        Ok(result) => {
            out(clean(&format!(
                "rolled back: generation {} is running",
                result["generation"]
            )));
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => refused(err),
    }
}

pub fn eval(code: &str) -> Result<ExitCode> {
    let mut client = Client::connect()?;
    match client.call_with_timeout("scripts.eval", json!({ "code": code }), APPLY_TIMEOUT) {
        Ok(result) => {
            out(clean(result["value"].as_str().unwrap_or("")));
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => refused(err),
    }
}

pub fn mode(name: Option<&str>) -> Result<ExitCode> {
    let mut client = Client::connect()?;
    let result = match name {
        Some(name) => client.call("mode.set", json!({ "name": name }))?,
        None => client.call("mode.get", json!({}))?,
    };
    out(clean(result["mode"].as_str().unwrap_or("")));
    Ok(ExitCode::SUCCESS)
}

pub fn hud(on: bool) -> Result<ExitCode> {
    Client::connect()?.call("hud.set", json!({ "on": on }))?;
    out(if on { "hud on" } else { "hud off" });
    Ok(ExitCode::SUCCESS)
}

// ---- api ----

pub fn api(types: bool, module: Option<&str>) -> Result<ExitCode> {
    if let Some(wanted) = module {
        let Some((_, source)) = std_lib::STD.iter().find(|(name, _)| *name == wanted) else {
            let names: Vec<&str> = std_lib::STD.iter().map(|(name, _)| *name).collect();
            eprintln!(
                "handos: there is no standard module {wanted:?}; there are: {}",
                names.join(", ")
            );
            return Ok(ExitCode::from(2));
        };
        out(source.trim_end());
    } else if types {
        out(std_lib::TYPES.trim_end());
    } else {
        out(reference(std_lib::TYPES).trim_end());
    }
    Ok(ExitCode::SUCCESS)
}

/// The type definitions as a list: one line per name with its full path, and under it what the
/// `--` comments above it say.
fn reference(definitions: &str) -> String {
    let mut list = String::new();
    // The tables and classes we are inside of.
    let mut inside: Vec<String> = Vec::new();
    let mut docs: Vec<&str> = Vec::new();
    let mut lines = definitions.lines();
    while let Some(line) = lines.next() {
        let line = line.trim();
        if let Some(comment) = line.strip_prefix("--") {
            docs.push(comment.trim_start_matches('-').trim());
            continue;
        }
        if line.is_empty() {
            docs.clear();
            continue;
        }
        // A signature may run over several lines.
        let mut line = line.to_owned();
        while line.matches('(').count() > line.matches(')').count() {
            let Some(more) = lines.next() else { break };
            let more = more.trim();
            if !more.starts_with("--") {
                if !line.ends_with('(') && !more.starts_with(')') {
                    line.push(' ');
                }
                line.push_str(more);
            }
        }
        if line == "end" || line.starts_with('}') {
            let name = inside.pop();
            // `} & {` goes on with the same table.
            if line.ends_with('{') {
                inside.extend(name);
            }
            docs.clear();
            continue;
        }
        let line = line.trim_end_matches([',', ';']);
        let line = line.strip_prefix("export ").unwrap_or(line);
        let line = line.strip_prefix("declare ").unwrap_or(line);
        if let Some(class) = line
            .strip_prefix("class ")
            .or_else(|| line.strip_prefix("extern type "))
        {
            let name = class.split_whitespace().next().unwrap_or(class);
            entry(&mut list, &format!("class {name}"), &docs);
            inside.push(name.to_owned());
        } else if let Some(opened) = line.strip_suffix('{') {
            let opened = opened.trim_end().trim_end_matches([':', '=']).trim_end();
            let name = opened.strip_prefix("type ").unwrap_or(opened);
            let path = match inside.last() {
                Some(table) => format!("{table}.{name}"),
                None => name.to_owned(),
            };
            entry(&mut list, &path, &docs);
            inside.push(path);
        } else if let Some(function) = line.strip_prefix("function ") {
            let text = match inside.last() {
                Some(table) if function.contains("(self") => format!("{table}:{function}"),
                Some(table) => format!("{table}.{function}"),
                None => function.to_owned(),
            };
            entry(&mut list, &text, &docs);
        } else {
            match inside.last() {
                Some(table) => entry(&mut list, &format!("{table}.{line}"), &docs),
                None => entry(&mut list, line, &docs),
            }
        }
        docs.clear();
    }
    list
}

fn entry(list: &mut String, name: &str, docs: &[&str]) {
    list.push_str(name);
    list.push('\n');
    for doc in docs.iter().filter(|doc| !doc.is_empty()) {
        list.push_str("    ");
        list.push_str(doc);
        list.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reference_lists_every_name_with_its_path_and_docs() {
        let list = reference(
            "-- A place on a screen.\n\
             export type Point = {\n\
             \tx: number,\n\
             }\n\
             \n\
             declare class Item\n\
             \t--- Takes it off the canvas.\n\
             \tfunction remove(self): ()\n\
             end\n\
             declare handos: {\n\
             \tcanvas: {\n\
             \t\ttext: (\n\
             \t\t\topts: { text: string }\n\
             \t\t) -> Item,\n\
             \t},\n\
             \tversion: string,\n\
             }\n\
             declare function print(...: any): ()\n",
        );
        assert_eq!(
            list,
            "Point\n    A place on a screen.\nPoint.x: number\nclass Item\n\
             Item:remove(self): ()\n    Takes it off the canvas.\nhandos\nhandos.canvas\n\
             handos.canvas.text: (opts: { text: string }) -> Item\nhandos.version: string\n\
             print(...: any): ()\n"
        );
    }

    #[test]
    fn terminal_control_characters_are_not_passed_on() {
        assert_eq!(clean("a\x1b[2Jb\r\n\tc"), "a?[2Jb?\n\tc");
    }

    #[test]
    fn log_lines_show_the_time_in_utc() {
        let line = json!({"t": 90_061.5, "level": "info", "package": "init", "text": "hi"});
        assert_eq!(log_line(&line), "01:01:01Z info  init: hi");
        assert_eq!(log_line(&json!({})), "      : ");
    }

    #[test]
    fn the_settings_template_is_valid_with_and_without_its_comments() {
        let path = Path::new("handos.yaml");
        assert_eq!(
            Settings::parse(SETTINGS_TEMPLATE, path).unwrap(),
            Settings::default()
        );
        let uncommented: String = SETTINGS_TEMPLATE
            .lines()
            .skip(3)
            .map(|line| format!("{}\n", line.strip_prefix("# ").unwrap_or(line)))
            .collect();
        Settings::parse(&uncommented, path).unwrap();
    }
}
