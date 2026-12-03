//! `pigwatch add`, `pigwatch remove` and `pigwatch hook`: wiring Pigwatch
//! into a coding agent so it reports without being asked.

use std::{
    io::Read,
    path::{Path, PathBuf},
};

use anyhow::Context;
use pigwatch::{Client, DEFAULT_SERVER, Status, Update};
use serde_json::{Map, Value, json};

const AGENTS_FILE: &str = include_str!("../AGENTS.md");
const BLOCK_START: &str = "<!-- pigwatch:start (managed by `pigwatch add`; edit outside this block) -->";
const BLOCK_END: &str = "<!-- pigwatch:end -->";
/// Events the Claude Code integration listens to.
const CLAUDE_EVENTS: &[&str] = &[
    "SessionStart",
    "UserPromptSubmit",
    "Stop",
    "SubagentStart",
    "SubagentStop",
    "SessionEnd",
];
/// Marks the hook commands this tool owns, so `add` and `remove` touch no others.
const HOOK_MARKER: &str = "hook claude";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Agent {
    Claude,
    Codex,
    Antigravity,
    Other,
}

impl std::str::FromStr for Agent {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().as_str() {
            "claude" | "claude-code" => Ok(Self::Claude),
            "codex" => Ok(Self::Codex),
            "antigravity" | "agy" => Ok(Self::Antigravity),
            "other" | "generic" => Ok(Self::Other),
            other => Err(format!(
                "unknown agent `{other}`; use claude, codex, antigravity, or other"
            )),
        }
    }
}

impl Agent {
    fn label(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
            Self::Antigravity => "Antigravity",
            Self::Other => "your agent",
        }
    }

    /// The instructions file this agent reads in a project.
    fn instructions_file(self, dir: &Path) -> PathBuf {
        // Claude Code's own file is CLAUDE.md; use it when the project has one.
        if self == Self::Claude && dir.join("CLAUDE.md").is_file() {
            dir.join("CLAUDE.md")
        } else {
            dir.join("AGENTS.md")
        }
    }
}

pub(crate) struct AddOptions {
    pub(crate) agent: Agent,
    pub(crate) dir: PathBuf,
    pub(crate) server: String,
    pub(crate) project: Option<String>,
    /// Write hooks to the shared `.claude/settings.json` instead of the
    /// personal `.claude/settings.local.json`.
    pub(crate) shared: bool,
    pub(crate) no_hooks: bool,
}

/// The instructions block for a project, pointed at `server`.
async fn instructions(options: &AddOptions, hooks: bool) -> String {
    // The running server's copy includes the message board bullet when the
    // board is on. Fall back to the built-in text when it can't be reached.
    let fetched = match Client::new(&options.server) {
        Ok(client) => client.agents_file().await.ok(),
        Err(_) => None,
    };
    let server = options.server.trim_end_matches('/');
    let mut text = fetched
        .unwrap_or_else(|| AGENTS_FILE.into())
        .replace("](docs/agents.md)", &format!("]({server}/docs/agents.md)"))
        .replace(DEFAULT_SERVER, server);
    if !text.ends_with('\n') {
        text.push('\n');
    }
    if let Some(project) = &options.project {
        text += &format!(
            "- Work in this folder belongs to the Pigwatch project `{project}`. Read its guide first (`GET {server}/api/projects/{project}` gives its location) and report with that `project_id`.\n"
        );
    }
    if hooks {
        text += "- Hooks report this session's start, each new request, turn ends, subagents and the session's end for you. Don't report those yourself. The session start message gives your `run_id` and `agent_id`; use them to report milestones in between, and pass the `run_id` to subagents with `main` as their parent.\n";
    }
    format!("{BLOCK_START}\n{}{BLOCK_END}\n", text)
}

/// Replaces the managed block in `existing`, or appends it. `None` removes it.
fn with_block(existing: &str, block: Option<&str>) -> String {
    let found = existing.find(BLOCK_START).and_then(|start| {
        let end = existing[start..].find(BLOCK_END)? + start + BLOCK_END.len();
        Some((start, end))
    });
    match (found, block) {
        (Some((start, end)), Some(block)) => {
            let after = existing[end..].strip_prefix('\n').unwrap_or(&existing[end..]);
            format!("{}{block}{after}", &existing[..start])
        }
        (Some((start, end)), None) => {
            let after = existing[end..].trim_start_matches('\n');
            let before = existing[..start].trim_end_matches('\n');
            match (before.is_empty(), after.is_empty()) {
                (true, _) => after.to_string(),
                (false, true) => format!("{before}\n"),
                (false, false) => format!("{before}\n\n{after}"),
            }
        }
        (None, Some(block)) if existing.trim().is_empty() => block.to_string(),
        (None, Some(block)) => format!("{}\n\n{block}", existing.trim_end_matches('\n')),
        (None, None) => existing.to_string(),
    }
}

fn read_or_empty(path: &Path) -> anyhow::Result<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error).with_context(|| format!("could not read {}", path.display())),
    }
}

fn settings_path(dir: &Path, shared: bool) -> PathBuf {
    let file = if shared {
        "settings.json"
    } else {
        "settings.local.json"
    };
    dir.join(".claude").join(file)
}

/// True for a hook group that holds one of this tool's commands.
fn is_ours(group: &Value) -> bool {
    group["hooks"].as_array().is_some_and(|hooks| {
        hooks.iter().any(|hook| {
            hook["command"]
                .as_str()
                .is_some_and(|command| command.contains("pigwatch") && command.contains(HOOK_MARKER))
        })
    })
}

/// Removes this tool's hook groups from Claude Code settings, leaving every
/// other hook and setting as it was. Returns whether anything changed.
fn strip_hooks(settings: &mut Map<String, Value>) -> bool {
    let Some(hooks) = settings.get_mut("hooks").and_then(Value::as_object_mut) else {
        return false;
    };
    let mut changed = false;
    for groups in hooks.values_mut().filter_map(Value::as_array_mut) {
        let before = groups.len();
        groups.retain(|group| !is_ours(group));
        changed |= groups.len() != before;
    }
    hooks.retain(|_, groups| groups.as_array().is_none_or(|groups| !groups.is_empty()));
    if hooks.is_empty() {
        settings.remove("hooks");
    }
    changed
}

fn load_settings(path: &Path) -> anyhow::Result<Map<String, Value>> {
    let text = read_or_empty(path)?;
    if text.trim().is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_str(&text) {
        Ok(Value::Object(settings)) => Ok(settings),
        Ok(_) => anyhow::bail!("{} is not a JSON object", path.display()),
        Err(error) => anyhow::bail!("{} is not valid JSON ({error}); fix it and run again", path.display()),
    }
}

fn save_settings(path: &Path, settings: &Map<String, Value>) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(settings)? + "\n";
    std::fs::write(path, text).with_context(|| format!("could not write {}", path.display()))
}

/// Quotes a value for the shell line Claude Code runs.
fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

fn install_hooks(options: &AddOptions) -> anyhow::Result<PathBuf> {
    let exe = std::env::current_exe().context("could not find the pigwatch binary")?;
    let mut command = format!(
        "{} {HOOK_MARKER} --server {}",
        shell_quote(&exe.to_string_lossy()),
        shell_quote(options.server.trim_end_matches('/'))
    );
    if let Some(project) = &options.project {
        command += &format!(" --project {}", shell_quote(project));
    }

    let path = settings_path(&options.dir, options.shared);
    let mut settings = load_settings(&path)?;
    strip_hooks(&mut settings);
    let hooks = settings
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .with_context(|| format!("`hooks` in {} is not an object", path.display()))?;
    for event in CLAUDE_EVENTS {
        let groups = hooks
            .entry(*event)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .with_context(|| format!("`hooks.{event}` in {} is not a list", path.display()))?;
        groups.push(json!({
            "hooks": [{ "type": "command", "command": command, "timeout": 10 }]
        }));
    }
    save_settings(&path, &settings)?;
    Ok(path)
}

pub(crate) async fn add(options: AddOptions) -> anyhow::Result<()> {
    anyhow::ensure!(
        options.dir.is_dir(),
        "{} is not a folder",
        options.dir.display()
    );
    let hooks = options.agent == Agent::Claude && !options.no_hooks;
    let file = options.agent.instructions_file(&options.dir);
    let block = instructions(&options, hooks).await;
    let updated = with_block(&read_or_empty(&file)?, Some(&block));
    std::fs::write(&file, updated).with_context(|| format!("could not write {}", file.display()))?;
    println!("Wrote the reporting instructions to {}", file.display());

    if hooks {
        let path = install_hooks(&options)?;
        println!("Installed Claude Code hooks in {}", path.display());
        println!("New Claude Code sessions in this folder now report on their own.");
        let exe = std::env::current_exe()?;
        if exe.components().any(|part| part.as_os_str() == "target") {
            println!(
                "Note: the hooks call {}, a build inside the checkout. Run `cargo install --path . --locked` and add again to use an installed copy.",
                exe.display()
            );
        }
    } else if options.agent != Agent::Claude {
        println!(
            "{} reports by following those instructions; Pigwatch has no hooks for it yet.",
            options.agent.label()
        );
    }
    Ok(())
}

pub(crate) fn remove(agent: Agent, dir: &Path) -> anyhow::Result<()> {
    let mut removed = false;
    // The block may sit in either file, whichever existed when it was added.
    for file in [dir.join("AGENTS.md"), dir.join("CLAUDE.md")] {
        let existing = read_or_empty(&file)?;
        if !existing.contains(BLOCK_START) {
            continue;
        }
        let updated = with_block(&existing, None);
        if updated.trim().is_empty() {
            std::fs::remove_file(&file)?;
            println!("Removed {} (it held only the Pigwatch instructions)", file.display());
        } else {
            std::fs::write(&file, updated)?;
            println!("Removed the Pigwatch instructions from {}", file.display());
        }
        removed = true;
    }
    if agent == Agent::Claude {
        for shared in [false, true] {
            let path = settings_path(dir, shared);
            if !path.is_file() {
                continue;
            }
            let mut settings = load_settings(&path)?;
            if strip_hooks(&mut settings) {
                save_settings(&path, &settings)?;
                println!("Removed the Pigwatch hooks from {}", path.display());
                removed = true;
            }
        }
    }
    if !removed {
        println!("Nothing to remove: Pigwatch isn't set up in {}", dir.display());
    }
    Ok(())
}

/// Letters, digits, dots, dashes and underscores only, as IDs require.
fn id_part(text: &str, max: usize) -> String {
    text.chars()
        .filter(|letter| letter.is_ascii_alphanumeric() || "-_.".contains(*letter))
        .take(max)
        .collect()
}

fn text<'a>(input: &'a Value, key: &str) -> Option<&'a str> {
    input[key].as_str().filter(|value| !value.trim().is_empty())
}

/// What one hook event becomes. `None` means the event isn't reported.
fn update_for(input: &Value, project: Option<&str>) -> Option<(Update, bool)> {
    let session = id_part(text(input, "session_id")?, 60);
    if session.is_empty() {
        return None;
    }
    let short: String = session.chars().take(8).collect();
    let run_id = format!("cc-{session}");
    let event = text(input, "hook_event_name")?;
    let subagent = |status, message: &str| {
        let id = id_part(text(input, "agent_id")?, 60);
        let mut update = Update::new(&run_id, format!("sub-{id}"), status, message);
        update.agent_name = Some(text(input, "agent_type").unwrap_or("Subagent").chars().take(120).collect());
        update.parent_agent_id = Some("main".into());
        update.tool = Some("Claude Code".into());
        Some(update)
    };
    let main = |status, message: String| Some(Update::new(&run_id, "main", status, message));

    let mut announce = false;
    let mut update = match event {
        "SessionStart" => {
            announce = true;
            let message = match text(input, "source") {
                Some("resume") => "Session resumed.",
                Some("clear") => "Session cleared and restarted.",
                Some("compact") => "Context compacted; continuing.",
                _ => "Session started.",
            };
            let mut update = main(Status::Running, message.into())?;
            let folder = text(input, "cwd")
                .and_then(|cwd| Path::new(cwd).file_name())
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Claude Code".into());
            update.run_name = Some(format!("{folder} · {short}").chars().take(120).collect());
            update.agent_name = Some("Claude Code session".into());
            update.thread = Some(session.clone());
            update.project_id = project.map(Into::into);
            update
        }
        // The prompt itself is never stored.
        "UserPromptSubmit" => main(Status::Running, "Working on a new request.".into())?,
        "Stop" => main(
            Status::Completed,
            "Finished the turn; waiting for the next request.".into(),
        )?,
        "SubagentStart" => subagent(Status::Running, "Subagent started.")?,
        "SubagentStop" => subagent(Status::Completed, "Subagent finished.")?,
        "SessionEnd" => {
            let reason = text(input, "reason").map_or(String::new(), |reason| {
                format!(" ({})", reason.chars().take(40).collect::<String>())
            });
            main(Status::Completed, format!("Session ended{reason}."))?
        }
        _ => return None,
    };
    update.tool = Some("Claude Code".into());
    // The effort level arrives as `{"level": "high"}`; accept a bare string too.
    update.reasoning = input["effort"]["level"]
        .as_str()
        .or_else(|| input["effort"].as_str())
        .filter(|level| !level.trim().is_empty())
        .map(|level| level.chars().take(120).collect());
    if !update.agent_id.starts_with("sub-") {
        update.model = text(input, "model").map(|model| model.chars().take(120).collect());
    }
    Some((update, announce))
}

/// Runs for every Claude Code hook event. It must never fail the session:
/// every error is swallowed and the exit status is always success.
pub(crate) async fn claude_hook(server: String, project: Option<String>) {
    let mut raw = String::new();
    if std::io::stdin().read_to_string(&mut raw).is_err() {
        return;
    }
    let Ok(input) = serde_json::from_str::<Value>(&raw) else {
        return;
    };
    let Some((mut update, announce)) = update_for(&input, project.as_deref()) else {
        return;
    };
    let Ok(client) = Client::new(&server) else {
        return;
    };
    let mut stored = client.report(&update).await.is_ok();
    // A project that was since removed must not silence the session.
    if !stored && update.project_id.take().is_some() {
        stored = client.report(&update).await.is_ok();
    }
    if !(announce && stored) {
        return;
    }

    // Later `pigwatch report` calls in this session pick these up.
    if let Some(env_file) = std::env::var_os("CLAUDE_ENV_FILE") {
        let lines = format!(
            "export PIGWATCH_URL={}\nexport PIGWATCH_RUN={}\nexport PIGWATCH_AGENT=main\n",
            shell_quote(&server),
            shell_quote(&update.run_id)
        );
        let _ = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(env_file)
            .and_then(|mut file| std::io::Write::write_all(&mut file, lines.as_bytes()));
    }
    let exe = std::env::current_exe()
        .map(|exe| exe.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "pigwatch".into());
    // SessionStart output is added to the session's context.
    println!(
        "Pigwatch is tracking this session at {server} as run_id `{run}`, agent_id `main`. \
         Session start, new requests, turn ends, subagents and session end are reported automatically. \
         Report milestones in between with: {exe} report --server {server} --run {run} --agent main \
         --status running --message '<what changed>'. Give subagents this run_id and parent `main`.",
        run = update.run_id
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_block_is_added_replaced_and_removed_in_place() {
        let block = format!("{BLOCK_START}\nnew\n{BLOCK_END}\n");
        assert_eq!(with_block("", Some(&block)), block);
        let added = with_block("# Mine\n\nKeep this.\n", Some(&block));
        assert_eq!(added, format!("# Mine\n\nKeep this.\n\n{block}"));

        let old = format!("# Mine\n\n{BLOCK_START}\nold\n{BLOCK_END}\n\n## After\n");
        let replaced = with_block(&old, Some(&block));
        assert_eq!(replaced, format!("# Mine\n\n{block}\n## After\n"));
        assert_eq!(with_block(&replaced, Some(&block)), replaced);
        assert_eq!(with_block(&replaced, None), "# Mine\n\n## After\n");
        assert_eq!(with_block(&added, None), "# Mine\n\nKeep this.\n");
        assert_eq!(with_block(&block, None), "");
    }

    #[test]
    fn only_pigwatch_hooks_are_removed() {
        let mut settings: Map<String, Value> = serde_json::from_value(json!({
            "permissions": { "allow": ["Bash(ls:*)"] },
            "hooks": {
                "Stop": [
                    { "hooks": [{ "type": "command", "command": "say done" }] },
                    { "hooks": [{ "type": "command", "command": "'/bin/pigwatch' hook claude --server 'x'" }] }
                ],
                "SessionEnd": [
                    { "hooks": [{ "type": "command", "command": "/bin/pigwatch hook claude" }] }
                ]
            }
        }))
        .unwrap();
        assert!(strip_hooks(&mut settings));
        assert_eq!(
            Value::Object(settings.clone()),
            json!({
                "permissions": { "allow": ["Bash(ls:*)"] },
                "hooks": { "Stop": [{ "hooks": [{ "type": "command", "command": "say done" }] }] }
            })
        );
        assert!(!strip_hooks(&mut settings));
    }

    #[test]
    fn hook_events_become_reports_without_prompt_text() {
        let start = json!({
            "hook_event_name": "SessionStart", "session_id": "0f3a-77/x", "source": "startup",
            "cwd": "/work/fhir-env", "model": "claude-opus-5-5"
        });
        let mut start = start;
        start["effort"] = json!({ "level": "high" });
        let (update, announce) = update_for(&start, Some("hpg")).unwrap();
        assert_eq!(update.reasoning.as_deref(), Some("high"));
        assert!(announce);
        assert_eq!(update.run_id, "cc-0f3a-77x");
        assert_eq!(update.run_name.as_deref(), Some("fhir-env · 0f3a-77x"));
        assert_eq!(update.model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(update.project_id.as_deref(), Some("hpg"));

        let prompt = json!({
            "hook_event_name": "UserPromptSubmit", "session_id": "0f3a", "prompt": "my secret plan"
        });
        let (update, announce) = update_for(&prompt, None).unwrap();
        assert!(!announce);
        assert!(!update.message.contains("secret"));

        let sub = json!({
            "hook_event_name": "SubagentStop", "session_id": "0f3a", "agent_id": "a1", "agent_type": "Explore"
        });
        let (update, _) = update_for(&sub, None).unwrap();
        assert_eq!((update.agent_id.as_str(), update.status), ("sub-a1", Status::Completed));
        assert_eq!(update.parent_agent_id.as_deref(), Some("main"));
        assert_eq!(update.agent_name.as_deref(), Some("Explore"));

        assert!(update_for(&json!({ "hook_event_name": "PreToolUse", "session_id": "0f3a" }), None).is_none());
        assert!(update_for(&json!({ "hook_event_name": "Stop" }), None).is_none());
    }
}
