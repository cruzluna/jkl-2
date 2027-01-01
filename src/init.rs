use anyhow::{Context, Result, bail};
use clap::ValueEnum;
use inquire::autocompletion::Replacement;
use inquire::{Autocomplete, CustomUserError, Select, Text};
use serde_json::{Map, Value, json};
use std::fmt;
use std::fs;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::Command;

const WORKING_HOOK_COMMAND: &str = "[ -n \"$TMUX\" ] || exit 0; jkl upsert \"$(tmux display-message -p '#S')\" --session-id \"$(tmux display-message -p '#{session_id}')\" --pane-id \"$(tmux display-message -p '#{pane_id}')\" --status working";
const BLOCKED_HOOK_COMMAND: &str = "[ -n \"$TMUX\" ] || exit 0; jkl upsert \"$(tmux display-message -p '#S')\" --session-id \"$(tmux display-message -p '#{session_id}')\" --pane-id \"$(tmux display-message -p '#{pane_id}')\" --status blocked";
const IDLE_HOOK_COMMAND: &str = "[ -n \"$TMUX\" ] || exit 0; jkl upsert \"$(tmux display-message -p '#S')\" --session-id \"$(tmux display-message -p '#{session_id}')\" --pane-id \"$(tmux display-message -p '#{pane_id}')\" --status idle";

const KIRO_NAME: &str = "jkl";
const KIRO_DESCRIPTION: &str = "Sync jkl status with Kiro activity";

const FIG_SPEC: &str = include_str!("../completions/fig/jkl.ts");
const TMUX_CONF_LINES: [&str; 3] = [
    "set -g @plugin 'cruzluna/jkl-2'",
    "set -g @jkl_force_bind_keys 'on'",
    "run '~/.tmux/plugins/tpm/tpm'",
];
const TMUX_CONF_OPTIONAL_LINES: [&str; 2] = [
    "set -g @jkl_agent_view_popup_width '80'",
    "set -g @jkl_agent_view_popup_height '20'",
];
const AGENTS_MD_APPEND_LINES: [&str; 10] = [
    "## jkl",
    "- When working inside tmux, use `jkl upsert` to keep jkl metadata current.",
    "- For pane updates, always use live tmux identifiers:",
    "  - Session name: `$(tmux display-message -p '#S')`",
    "  - Session id: `$(tmux display-message -p '#{session_id}')`",
    "  - Pane id: `$(tmux display-message -p '#{pane_id}')`",
    "- Pane example: `jkl upsert \"$(tmux display-message -p '#S')\" --session-id \"$(tmux display-message -p '#{session_id}')\" --pane-id \"$(tmux display-message -p '#{pane_id}')\" --status working`",
    "- Pane context example: `jkl upsert \"$(tmux display-message -p '#S')\" --session-id \"$(tmux display-message -p '#{session_id}')\" --pane-id \"$(tmux display-message -p '#{pane_id}')\" --context \"triage auth bug\"`",
    "- Session example: `jkl upsert \"$(tmux display-message -p '#S')\" --session-id \"$(tmux display-message -p '#{session_id}')\" --status idle --context \"need review\"`",
    "- If you update session or pane context, keep it under 10 words.",
];
const ALL_PROMPT_TOOLS: [InitTool; 4] = [
    InitTool::Claude,
    InitTool::Cursor,
    InitTool::Kiro,
    InitTool::Codex,
];
const HOOK_PROMPT_TOOLS: [InitTool; 4] = [
    InitTool::Claude,
    InitTool::Cursor,
    InitTool::Kiro,
    InitTool::Codex,
];

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub enum InitTool {
    Claude,
    Cursor,
    Kiro,
    Codex,
}

impl fmt::Display for InitTool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Kiro => write!(f, "kiro"),
            Self::Claude => write!(f, "claude"),
            Self::Cursor => write!(f, "cursor"),
            Self::Codex => write!(f, "codex"),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub enum InitScope {
    Local,
    Global,
}

impl fmt::Display for InitScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Local => write!(f, "local"),
            Self::Global => write!(f, "global"),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub enum InitPromptOption {
    Hooks,
    #[value(
        name = "AGENTS.md",
        alias = "agents.md",
        alias = "agents-md",
        alias = "agents"
    )]
    AgentsMd,
    #[value(name = "tmux.conf", alias = "tmux-conf", alias = "tmux_conf")]
    TmuxConf,
}

impl fmt::Display for InitPromptOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Hooks => write!(f, "hooks"),
            Self::AgentsMd => write!(f, "AGENTS.md"),
            Self::TmuxConf => write!(f, "tmux.conf"),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum InitTarget {
    Hooks,
    FigAutocomplete,
}

impl fmt::Display for InitTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Hooks => write!(f, "hooks"),
            Self::FigAutocomplete => write!(f, "fig-autocomplete"),
        }
    }
}

pub fn run_interactive() -> Result<()> {
    ensure_interactive_terminal()?;

    let target = Select::new(
        "What do you want to initialize?",
        vec![InitTarget::Hooks, InitTarget::FigAutocomplete],
    )
    .prompt()
    .context("prompt for init target")?;

    match target {
        InitTarget::Hooks => run_hooks(None, None, None, None, false),
        InitTarget::FigAutocomplete => run_fig_autocomplete(),
    }
}

pub fn run_hooks(
    tool: Option<InitTool>,
    scope: Option<InitScope>,
    agents_dir: Option<PathBuf>,
    config_paths: Option<Vec<PathBuf>>,
    non_interactive: bool,
) -> Result<()> {
    let tool = resolve_tool(
        tool,
        non_interactive,
        &[
            InitTool::Claude,
            InitTool::Codex,
            InitTool::Cursor,
            InitTool::Kiro,
        ],
        "Select the tool to initialize hooks for:",
        "--tool is required when using --non-interactive",
    )?;
    let scope = resolve_scope(scope, non_interactive)?;

    match tool {
        InitTool::Claude => {
            if config_paths.is_some() {
                bail!("--agent-config is only supported for --tool kiro, cursor, or codex");
            }
            if agents_dir.is_some() {
                bail!("--agent-config-dir is only supported for --tool kiro");
            }
            let path = hooks_config_path(tool, scope)?;
            apply_hooks_to_file(&path, tool)?;
        }
        InitTool::Kiro => {
            let paths = resolve_kiro_hook_paths(scope, agents_dir, config_paths, non_interactive)?;
            if paths.is_empty() {
                println!("No Kiro agent configs selected. No files updated.");
                return Ok(());
            }
            for path in paths {
                apply_hooks_to_file(&path, tool)?;
            }
        }
        InitTool::Cursor => {
            if agents_dir.is_some() {
                bail!("--agent-config-dir is only supported for --tool kiro");
            }
            let paths = resolve_cursor_hook_paths(scope, config_paths)?;
            for path in paths {
                apply_hooks_to_file(&path, tool)?;
            }
        }
        InitTool::Codex => {
            if agents_dir.is_some() {
                bail!("--agent-config-dir is only supported for --tool kiro");
            }
            let paths = resolve_codex_hook_paths(scope, config_paths)?;
            for path in paths {
                apply_hooks_to_file(&path, tool)?;
            }
        }
    }

    Ok(())
}

pub fn run_fig_autocomplete() -> Result<()> {
    let fig_repo_dir = ensure_fig_repo_dir()?;

    if !command_in_path("npm") {
        bail!("npm is required but was not found in PATH");
    }

    let spec_dest = fig_repo_dir.join("src").join("jkl.ts");
    write_file_if_changed(&spec_dest, FIG_SPEC.as_bytes())?;
    println!("Synced spec to: {}", spec_dest.display());

    run_command(
        Command::new("npm")
            .arg("run")
            .arg("build")
            .current_dir(&fig_repo_dir),
        "build Fig autocomplete",
    )?;

    println!("Fig autocomplete build complete.");
    Ok(())
}

pub fn run_prompts(provider: Option<InitTool>, option: Option<InitPromptOption>) -> Result<()> {
    println!("{}", render_prompts(provider, option)?);
    Ok(())
}

fn render_prompts(provider: Option<InitTool>, option: Option<InitPromptOption>) -> Result<String> {
    if let (Some(provider), Some(option)) = (provider, option)
        && !provider_supports_prompt_option(provider, option)
    {
        return Ok(format!(
            "{} does not support {} prompts.",
            prompt_provider_name(provider),
            option
        ));
    }

    if option == Some(InitPromptOption::AgentsMd) {
        return Ok(render_agents_append_snippet());
    }

    let options = option.map(|choice| vec![choice]).unwrap_or_else(|| {
        vec![
            InitPromptOption::Hooks,
            InitPromptOption::AgentsMd,
            InitPromptOption::TmuxConf,
        ]
    });

    let mut sections = Vec::new();
    for option in options {
        match option {
            InitPromptOption::Hooks => {
                let tools = prompt_tools_for_option(provider, option, &HOOK_PROMPT_TOOLS);
                if !tools.is_empty() {
                    sections.push(render_hooks_prompt(&tools)?);
                }
            }
            InitPromptOption::AgentsMd => {
                let tools = provider
                    .map(|tool| vec![tool])
                    .unwrap_or_else(|| ALL_PROMPT_TOOLS.to_vec());
                sections.push(render_agents_prompt(&tools));
            }
            InitPromptOption::TmuxConf => {
                let tools = provider
                    .map(|tool| vec![tool])
                    .unwrap_or_else(|| ALL_PROMPT_TOOLS.to_vec());
                sections.push(render_tmux_prompt(&tools));
            }
        }
    }

    Ok(sections.join("\n\n"))
}

fn provider_supports_prompt_option(provider: InitTool, option: InitPromptOption) -> bool {
    match option {
        InitPromptOption::Hooks => HOOK_PROMPT_TOOLS.contains(&provider),
        InitPromptOption::AgentsMd | InitPromptOption::TmuxConf => true,
    }
}

fn prompt_tools_for_option(
    provider: Option<InitTool>,
    option: InitPromptOption,
    supported_tools: &[InitTool],
) -> Vec<InitTool> {
    match provider {
        Some(tool) if provider_supports_prompt_option(tool, option) => vec![tool],
        Some(_) => Vec::new(),
        None => supported_tools.to_vec(),
    }
}

fn render_hooks_prompt(tools: &[InitTool]) -> Result<String> {
    let mut sections = vec!["Hooks".to_string()];
    for tool in tools {
        let config = hook_config_snippet(*tool)?;
        sections.push(format!(
            "{}\nConfig paths:\n{}\nConfig:\n{}",
            prompt_provider_name(*tool),
            hook_path_hints(*tool)
                .iter()
                .map(|path| format!("- {path}"))
                .collect::<Vec<_>>()
                .join("\n"),
            config
        ));
    }
    Ok(sections.join("\n\n"))
}

fn render_agents_prompt(tools: &[InitTool]) -> String {
    format!(
        "AGENTS.md\n\nProviders: {}\nAppend this to `AGENTS.md`:\n{}",
        render_tool_list(tools),
        render_agents_append_snippet()
    )
}

fn render_agents_append_snippet() -> String {
    AGENTS_MD_APPEND_LINES.join("\n")
}

fn render_tmux_prompt(tools: &[InitTool]) -> String {
    format!(
        "tmux.conf\n\nProviders: {}\nAdd these lines to `~/.tmux.conf`:\n{}\nOptional — configure the TUI agent view popup size (tmux popup dimensions; cells or percentages; plugin defaults to 40% by 40%):\n{}\nThen reload tmux. If TPM still needs to install the plugin, run:\n{}\nAfter reloading, open the list right away with `<prefix> f` (or your configured agent view key).",
        render_tool_list(tools),
        TMUX_CONF_LINES
            .iter()
            .map(|line| format!("- {line}"))
            .collect::<Vec<_>>()
            .join("\n"),
        TMUX_CONF_OPTIONAL_LINES
            .iter()
            .map(|line| format!("- {line}"))
            .collect::<Vec<_>>()
            .join("\n"),
        "tmux run-shell \"~/.tmux/plugins/tpm/bin/install_plugins\""
    )
}

fn render_tool_list(tools: &[InitTool]) -> String {
    tools
        .iter()
        .map(|tool| prompt_provider_name(*tool))
        .collect::<Vec<_>>()
        .join(", ")
}

fn prompt_provider_name(tool: InitTool) -> &'static str {
    match tool {
        InitTool::Claude => "Claude Code",
        InitTool::Cursor => "Cursor",
        InitTool::Kiro => "Kiro CLI",
        InitTool::Codex => "Codex",
    }
}

fn hook_path_hints(tool: InitTool) -> &'static [&'static str] {
    match tool {
        InitTool::Claude => &[".claude/settings.local.json", "~/.claude/settings.json"],
        InitTool::Cursor => &[".cursor/hooks.json", "~/.cursor/hooks.json"],
        InitTool::Kiro => &[".kiro/agents/jkl.json", "~/.kiro/agents/jkl.json"],
        InitTool::Codex => &[".codex/hooks.json", "~/.codex/hooks.json"],
    }
}

fn hook_config_snippet(tool: InitTool) -> Result<String> {
    let mut root = Value::Object(Map::new());
    match tool {
        InitTool::Claude => {
            ensure_claude_hooks(&mut root)?;
        }
        InitTool::Cursor => {
            ensure_cursor_hooks(&mut root)?;
        }
        InitTool::Kiro => {
            ensure_kiro_hooks(&mut root)?;
        }
        InitTool::Codex => {
            ensure_codex_hooks(&mut root)?;
        }
    }

    serde_json::to_string_pretty(&root).context("serialize hook config")
}

fn resolve_tool(
    tool: Option<InitTool>,
    non_interactive: bool,
    allowed_tools: &[InitTool],
    prompt: &str,
    missing_tool_message: &str,
) -> Result<InitTool> {
    if let Some(tool) = tool {
        if allowed_tools.contains(&tool) {
            return Ok(tool);
        }
        bail!("unsupported tool '{}' for this init command", tool);
    }

    if non_interactive {
        bail!("{missing_tool_message}");
    }

    ensure_interactive_terminal()?;
    Select::new(prompt, allowed_tools.to_vec())
        .prompt()
        .context("prompt for tool selection")
}

fn resolve_scope(scope: Option<InitScope>, non_interactive: bool) -> Result<InitScope> {
    if let Some(scope) = scope {
        return Ok(scope);
    }

    if non_interactive {
        bail!("--scope is required when using --non-interactive");
    }

    ensure_interactive_terminal()?;
    Select::new(
        "Select where to initialize:",
        vec![InitScope::Global, InitScope::Local],
    )
    .prompt()
    .context("prompt for scope selection")
}

fn apply_hooks_to_file(path: &Path, tool: InitTool) -> Result<()> {
    let existed_before = path.exists();
    let mut root = load_json_object_or_empty(path)?;
    let before = if existed_before {
        serde_json::to_string_pretty(&root).context("serialize previous JSON config")?
    } else {
        String::new()
    };
    let changed = match tool {
        InitTool::Claude => ensure_claude_hooks(&mut root)?,
        InitTool::Cursor => ensure_cursor_hooks(&mut root)?,
        InitTool::Kiro => ensure_kiro_hooks(&mut root)?,
        InitTool::Codex => ensure_codex_hooks(&mut root)?,
    };

    if changed || !existed_before {
        let after = serde_json::to_string_pretty(&root).context("serialize updated JSON config")?;
        write_json_pretty(path, &root)?;
        println!("Initialized hooks at {}", path.display());
        let diff = format_line_diff(&before, &after);
        if !diff.is_empty() {
            println!("{diff}");
        }
    } else {
        println!("Hooks already configured at {}", path.display());
    }

    Ok(())
}

fn hooks_config_path(tool: InitTool, scope: InitScope) -> Result<PathBuf> {
    let home = home_dir()?;

    Ok(match (tool, scope) {
        (InitTool::Claude, InitScope::Global) => home.join(".claude").join("settings.json"),
        (InitTool::Claude, InitScope::Local) => std::env::current_dir()?
            .join(".claude")
            .join("settings.local.json"),
        (InitTool::Cursor, InitScope::Global) => home.join(".cursor").join("hooks.json"),
        (InitTool::Cursor, InitScope::Local) => {
            std::env::current_dir()?.join(".cursor").join("hooks.json")
        }
        (InitTool::Kiro, InitScope::Global) => home.join(".kiro").join("agents").join("jkl.json"),
        (InitTool::Kiro, InitScope::Local) => std::env::current_dir()?
            .join(".kiro")
            .join("agents")
            .join("jkl.json"),
        (InitTool::Codex, InitScope::Global) => home.join(".codex").join("hooks.json"),
        (InitTool::Codex, InitScope::Local) => {
            std::env::current_dir()?.join(".codex").join("hooks.json")
        }
    })
}

fn kiro_agents_dir(scope: InitScope) -> Result<PathBuf> {
    let home = home_dir()?;
    let cwd = std::env::current_dir()?;
    Ok(match scope {
        InitScope::Local => cwd.join(".kiro").join("agents"),
        InitScope::Global => home.join(".kiro").join("agents"),
    })
}

fn resolve_kiro_hook_paths(
    scope: InitScope,
    agents_dir_override: Option<PathBuf>,
    config_paths: Option<Vec<PathBuf>>,
    non_interactive: bool,
) -> Result<Vec<PathBuf>> {
    if let Some(paths) = config_paths {
        let normalized = normalize_user_paths(paths)?;
        if normalized.is_empty() {
            bail!("at least one --config path is required");
        }
        return Ok(normalized);
    }

    let agents_dir = resolve_kiro_agents_dir(scope, agents_dir_override, non_interactive)?;

    if non_interactive {
        return Ok(vec![agents_dir.join("jkl.json")]);
    }

    ensure_interactive_terminal()?;
    let detected = discover_kiro_agent_configs(&agents_dir)?;
    if detected.is_empty() {
        return Ok(Vec::new());
    }

    select_kiro_configs_with_enter(detected)
}

fn resolve_cursor_hook_paths(
    scope: InitScope,
    config_paths: Option<Vec<PathBuf>>,
) -> Result<Vec<PathBuf>> {
    if let Some(paths) = config_paths {
        return normalize_user_paths(paths);
    }

    Ok(vec![hooks_config_path(InitTool::Cursor, scope)?])
}

fn resolve_codex_hook_paths(
    scope: InitScope,
    config_paths: Option<Vec<PathBuf>>,
) -> Result<Vec<PathBuf>> {
    if let Some(paths) = config_paths {
        return normalize_user_paths(paths);
    }

    Ok(vec![hooks_config_path(InitTool::Codex, scope)?])
}

fn discover_kiro_agent_configs(agents_dir: &Path) -> Result<Vec<PathChoice>> {
    if !agents_dir.exists() {
        return Ok(Vec::new());
    }

    let mut choices = Vec::new();
    for entry in fs::read_dir(agents_dir)
        .with_context(|| format!("read Kiro agents directory {}", agents_dir.display()))?
    {
        let entry = entry.context("read directory entry")?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("unknown.json");
        choices.push(PathChoice {
            label: format!("{} ({})", file_name, path.display()),
            path,
        });
    }
    choices.sort_by(|a, b| a.label.cmp(&b.label));
    Ok(choices)
}

fn select_kiro_configs_with_enter(detected: Vec<PathChoice>) -> Result<Vec<PathBuf>> {
    let mut remaining = detected;
    let mut selected = Vec::new();

    loop {
        let finish_label = if selected.is_empty() {
            "Finish selection (no files selected)".to_string()
        } else {
            format!("Finish selection (apply to {} selected)", selected.len())
        };
        let mut options = Vec::with_capacity(remaining.len() + 1);
        if !selected.is_empty() {
            options.push(finish_label.clone());
        }
        options.extend(remaining.iter().map(|choice| choice.label.clone()));
        if selected.is_empty() {
            options.push(finish_label.clone());
        }

        let prompt = format!(
            "Select Kiro agent config file (selected: {}, choose 'Finish selection' when done):",
            selected.len()
        );
        let picked = Select::new(prompt.as_str(), options)
            .prompt()
            .context("prompt for Kiro config file selection")?;

        if picked == finish_label {
            break;
        }

        if let Some(index) = remaining.iter().position(|choice| choice.label == picked) {
            let choice = remaining.remove(index);
            selected.push(choice.path);
        }

        if remaining.is_empty() {
            break;
        }
    }

    Ok(selected)
}

fn resolve_kiro_agents_dir(
    scope: InitScope,
    override_dir: Option<PathBuf>,
    non_interactive: bool,
) -> Result<PathBuf> {
    let default_dir = kiro_agents_dir(scope)?;
    if let Some(dir) = override_dir {
        return absolutize_path(dir);
    }

    if non_interactive {
        return Ok(default_dir);
    }

    ensure_interactive_terminal()?;
    let raw = Text::new(&format!(
        "Agent config directory [{}]:",
        default_dir.display()
    ))
    .with_autocomplete(DirectoryCompleter)
    .with_help_message("Enter for default, or type an override path (Tab to autocomplete)")
    .prompt()
    .context("prompt for Kiro agents directory")?;

    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(default_dir);
    }
    absolutize_path(PathBuf::from(trimmed))
}

#[derive(Clone, Default)]
struct DirectoryCompleter;

impl DirectoryCompleter {
    fn suggestions_for(&self, input: &str, cwd: &Path, home: Option<&Path>) -> Vec<String> {
        let (display_prefix, search_dir, needle) = split_path_for_completion(input, cwd, home);

        let Ok(entries) = fs::read_dir(&search_dir) else {
            return Vec::new();
        };

        let mut matches = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if !needle.starts_with('.') && name.starts_with('.') {
                continue;
            }
            if name.starts_with(&needle) {
                matches.push(format!("{display_prefix}{name}/"));
            }
        }
        matches.sort();
        matches
    }
}

impl Autocomplete for DirectoryCompleter {
    fn get_suggestions(&mut self, input: &str) -> Result<Vec<String>, CustomUserError> {
        let Ok(cwd) = std::env::current_dir() else {
            return Ok(Vec::new());
        };
        let home = std::env::var_os("HOME").map(PathBuf::from);
        Ok(self.suggestions_for(input, &cwd, home.as_deref()))
    }

    fn get_completion(
        &mut self,
        input: &str,
        highlighted_suggestion: Option<String>,
    ) -> Result<Replacement, CustomUserError> {
        if let Some(suggestion) = highlighted_suggestion {
            return Ok(Some(suggestion));
        }

        let suggestions = self.get_suggestions(input)?;
        if suggestions.is_empty() {
            return Ok(None);
        }
        if suggestions.len() == 1 {
            return Ok(Some(suggestions[0].clone()));
        }

        let prefix = longest_common_prefix(&suggestions);
        if prefix.len() > input.len() {
            Ok(Some(prefix))
        } else {
            Ok(None)
        }
    }
}

fn split_path_for_completion(
    input: &str,
    cwd: &Path,
    home: Option<&Path>,
) -> (String, PathBuf, String) {
    if input.is_empty() {
        return (String::new(), cwd.to_path_buf(), String::new());
    }

    let (display_prefix, needle) = match input.rfind('/') {
        Some(idx) => (&input[..=idx], &input[idx + 1..]),
        None => ("", input),
    };

    let search_dir = if display_prefix.is_empty() {
        cwd.to_path_buf()
    } else {
        expand_tilde(Path::new(display_prefix), home)
            .map(|expanded| {
                if expanded.is_absolute() {
                    expanded
                } else {
                    cwd.join(expanded)
                }
            })
            .unwrap_or_else(|| cwd.join(display_prefix))
    };

    (display_prefix.to_string(), search_dir, needle.to_string())
}

fn longest_common_prefix(items: &[String]) -> String {
    let Some(first) = items.first() else {
        return String::new();
    };
    let mut prefix = first.clone();
    for item in &items[1..] {
        let shared = prefix
            .chars()
            .zip(item.chars())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a)
            .collect::<String>();
        prefix = shared;
        if prefix.is_empty() {
            break;
        }
    }
    prefix
}

fn format_line_diff(before: &str, after: &str) -> String {
    if before == after {
        return String::new();
    }

    let before_lines: Vec<&str> = if before.is_empty() {
        Vec::new()
    } else {
        before.lines().collect()
    };
    let after_lines: Vec<&str> = if after.is_empty() {
        Vec::new()
    } else {
        after.lines().collect()
    };

    let mut prefix = 0;
    while prefix < before_lines.len()
        && prefix < after_lines.len()
        && before_lines[prefix] == after_lines[prefix]
    {
        prefix += 1;
    }

    let mut suffix = 0;
    while suffix < before_lines.len().saturating_sub(prefix)
        && suffix < after_lines.len().saturating_sub(prefix)
        && before_lines[before_lines.len() - 1 - suffix]
            == after_lines[after_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let mut out = Vec::new();
    for line in &before_lines[prefix..before_lines.len() - suffix] {
        out.push(format!("- {line}"));
    }
    for line in &after_lines[prefix..after_lines.len() - suffix] {
        out.push(format!("+ {line}"));
    }
    out.join("\n")
}

fn expand_tilde(path: &Path, home: Option<&Path>) -> Option<PathBuf> {
    let home = home?;
    let raw = path.to_str()?;
    if raw == "~" {
        return Some(home.to_path_buf());
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        return Some(home.join(rest));
    }
    None
}

fn absolutize_path(path: PathBuf) -> Result<PathBuf> {
    let cwd = std::env::current_dir().context("resolve current working directory")?;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    Ok(absolutize_from_with_home(path, &cwd, home.as_deref()))
}

fn absolutize_from(path: PathBuf, cwd: &Path) -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    absolutize_from_with_home(path, cwd, home.as_deref())
}

fn absolutize_from_with_home(path: PathBuf, cwd: &Path, home: Option<&Path>) -> PathBuf {
    let expanded = expand_tilde(&path, home).unwrap_or(path);
    if expanded.is_absolute() {
        expanded
    } else {
        cwd.join(expanded)
    }
}

fn normalize_user_paths(paths: Vec<PathBuf>) -> Result<Vec<PathBuf>> {
    let cwd = std::env::current_dir().context("resolve current working directory")?;
    normalize_user_paths_from(paths, &cwd)
}

fn normalize_user_paths_from(paths: Vec<PathBuf>, cwd: &Path) -> Result<Vec<PathBuf>> {
    let mut normalized = Vec::new();
    for path in paths {
        if path.as_os_str().is_empty() {
            continue;
        }
        let resolved = absolutize_from(path, cwd);
        if !normalized.iter().any(|existing| existing == &resolved) {
            normalized.push(resolved);
        }
    }
    if normalized.is_empty() {
        bail!("at least one config path is required");
    }
    Ok(normalized)
}

fn load_json_object_or_empty(path: &Path) -> Result<Value> {
    if !path.exists() {
        return Ok(Value::Object(Map::new()));
    }

    let content = fs::read_to_string(path)
        .with_context(|| format!("read JSON config at {}", path.display()))?;
    if content.trim().is_empty() {
        return Ok(Value::Object(Map::new()));
    }

    let parsed: Value = serde_json::from_str(&content)
        .with_context(|| format!("parse JSON config at {}", path.display()))?;
    if !parsed.is_object() {
        bail!("expected JSON object at {}", path.display());
    }

    Ok(parsed)
}

fn write_json_pretty(path: &Path, value: &Value) -> Result<()> {
    let parent = path
        .parent()
        .context("resolve config file parent directory")?;
    fs::create_dir_all(parent)
        .with_context(|| format!("create config directory {}", parent.display()))?;

    let serialized = serde_json::to_string_pretty(value).context("serialize JSON config")?;
    fs::write(path, format!("{serialized}\n"))
        .with_context(|| format!("write JSON config at {}", path.display()))
}

fn ensure_claude_hooks(root: &mut Value) -> Result<bool> {
    let mut changed = false;
    changed |= ensure_claude_hook(root, "UserPromptSubmit", None, WORKING_HOOK_COMMAND)?;
    changed |= ensure_claude_hook(root, "PermissionRequest", None, BLOCKED_HOOK_COMMAND)?;
    changed |= ensure_claude_hook(
        root,
        "Notification",
        Some("permission_prompt|elicitation_dialog"),
        BLOCKED_HOOK_COMMAND,
    )?;
    changed |= ensure_claude_hook(root, "Notification", Some("idle_prompt"), IDLE_HOOK_COMMAND)?;
    changed |= ensure_claude_hook(root, "Stop", None, IDLE_HOOK_COMMAND)?;
    Ok(changed)
}

fn ensure_claude_hook(
    root: &mut Value,
    event: &str,
    matcher: Option<&str>,
    command: &str,
) -> Result<bool> {
    let root_obj = root
        .as_object_mut()
        .context("claude config root must be a JSON object")?;
    let hooks = object_field(root_obj, "hooks")?;
    let event_entries = array_field(hooks, event)?;

    if nested_hook_event_contains_command(event_entries, matcher, command) {
        return Ok(false);
    }

    let mut entry = json!({
        "hooks": [
            {
                "type": "command",
                "command": command
            }
        ]
    });
    if let Some(matcher) = matcher
        && let Some(entry_obj) = entry.as_object_mut()
    {
        entry_obj.insert("matcher".to_string(), Value::String(matcher.to_string()));
    }
    event_entries.push(entry);

    Ok(true)
}

fn nested_hook_event_contains_command(
    entries: &[Value],
    matcher: Option<&str>,
    command: &str,
) -> bool {
    entries.iter().any(|entry| {
        if entry.get("matcher").and_then(Value::as_str) != matcher {
            return false;
        }
        entry
            .get("hooks")
            .and_then(Value::as_array)
            .is_some_and(|hooks| {
                hooks.iter().any(|hook| {
                    hook.get("type").and_then(Value::as_str) == Some("command")
                        && hook.get("command").and_then(Value::as_str) == Some(command)
                })
            })
    })
}

fn ensure_codex_hooks(root: &mut Value) -> Result<bool> {
    let mut changed = false;
    // Codex does not fire Stop when a turn is interrupted (Esc), so a pane can
    // stay stuck on "working". SessionStart resets it to idle whenever Codex
    // starts, resumes, or the conversation is cleared. "compact" is excluded
    // because compaction can happen mid-turn.
    changed |= ensure_codex_hook(
        root,
        "SessionStart",
        Some("startup|resume|clear"),
        IDLE_HOOK_COMMAND,
    )?;
    changed |= ensure_codex_hook(root, "UserPromptSubmit", None, WORKING_HOOK_COMMAND)?;
    changed |= ensure_codex_hook(root, "PermissionRequest", None, BLOCKED_HOOK_COMMAND)?;
    changed |= ensure_codex_hook(root, "PostToolUse", None, WORKING_HOOK_COMMAND)?;
    changed |= ensure_codex_hook(root, "Stop", None, IDLE_HOOK_COMMAND)?;
    Ok(changed)
}

fn ensure_codex_hook(
    root: &mut Value,
    event: &str,
    matcher: Option<&str>,
    command: &str,
) -> Result<bool> {
    let root_obj = root
        .as_object_mut()
        .context("codex config root must be a JSON object")?;
    let hooks = object_field(root_obj, "hooks")?;
    let event_entries = array_field(hooks, event)?;

    if nested_hook_event_contains_command(event_entries, matcher, command) {
        return Ok(false);
    }

    let mut entry = json!({
        "hooks": [
            {
                "type": "command",
                "command": command
            }
        ]
    });
    if let Some(matcher) = matcher
        && let Some(entry_obj) = entry.as_object_mut()
    {
        entry_obj.insert("matcher".to_string(), Value::String(matcher.to_string()));
    }
    event_entries.push(entry);

    Ok(true)
}

fn ensure_kiro_hooks(root: &mut Value) -> Result<bool> {
    let root_obj = root
        .as_object_mut()
        .context("kiro config root must be a JSON object")?;

    let mut changed = false;
    if !root_obj.contains_key("name") {
        root_obj.insert("name".to_string(), Value::String(KIRO_NAME.to_string()));
        changed = true;
    }
    if !root_obj.contains_key("description") {
        root_obj.insert(
            "description".to_string(),
            Value::String(KIRO_DESCRIPTION.to_string()),
        );
        changed = true;
    }

    let hooks = object_field(root_obj, "hooks")?;
    changed |= ensure_kiro_hook_event(hooks, "userPromptSubmit", WORKING_HOOK_COMMAND)?;
    changed |= ensure_kiro_hook_event(hooks, "preToolUse", BLOCKED_HOOK_COMMAND)?;
    changed |= ensure_kiro_hook_event(hooks, "postToolUse", WORKING_HOOK_COMMAND)?;
    changed |= ensure_kiro_hook_event(hooks, "stop", IDLE_HOOK_COMMAND)?;

    Ok(changed)
}

fn ensure_kiro_hook_event(
    hooks: &mut Map<String, Value>,
    event: &str,
    command: &str,
) -> Result<bool> {
    let event_entries = array_field(hooks, event)?;

    if event_entries
        .iter()
        .any(|entry| entry.get("command").and_then(Value::as_str) == Some(command))
    {
        return Ok(false);
    }

    event_entries.push(json!({ "command": command }));
    Ok(true)
}

fn ensure_cursor_hooks(root: &mut Value) -> Result<bool> {
    let root_obj = root
        .as_object_mut()
        .context("cursor config root must be a JSON object")?;

    let mut changed = false;
    if !root_obj.contains_key("version") {
        root_obj.insert("version".to_string(), json!(1));
        changed = true;
    }

    let hooks = object_field(root_obj, "hooks")?;
    changed |= ensure_cursor_hook_event(hooks, "beforeSubmitPrompt", WORKING_HOOK_COMMAND)?;
    changed |= ensure_cursor_hook_event(hooks, "beforeShellExecution", BLOCKED_HOOK_COMMAND)?;
    changed |= ensure_cursor_hook_event(hooks, "afterShellExecution", WORKING_HOOK_COMMAND)?;
    changed |= ensure_cursor_hook_event(hooks, "beforeMCPExecution", BLOCKED_HOOK_COMMAND)?;
    changed |= ensure_cursor_hook_event(hooks, "afterMCPExecution", WORKING_HOOK_COMMAND)?;
    changed |= ensure_cursor_hook_event(hooks, "stop", IDLE_HOOK_COMMAND)?;
    Ok(changed)
}

fn ensure_cursor_hook_event(
    hooks: &mut Map<String, Value>,
    event: &str,
    command: &str,
) -> Result<bool> {
    let event_entries = array_field(hooks, event)?;

    if event_entries
        .iter()
        .any(|entry| entry.get("command").and_then(Value::as_str) == Some(command))
    {
        return Ok(false);
    }

    event_entries.push(json!({ "command": command }));
    Ok(true)
}

fn object_field<'a>(
    object: &'a mut Map<String, Value>,
    key: &str,
) -> Result<&'a mut Map<String, Value>> {
    let value = object
        .entry(key.to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    value
        .as_object_mut()
        .with_context(|| format!("'{}' must be a JSON object", key))
}

fn array_field<'a>(object: &'a mut Map<String, Value>, key: &str) -> Result<&'a mut Vec<Value>> {
    let value = object
        .entry(key.to_string())
        .or_insert_with(|| Value::Array(Vec::new()));
    value
        .as_array_mut()
        .with_context(|| format!("'{}' must be a JSON array", key))
}

fn write_file_if_changed(path: &Path, content: &[u8]) -> Result<bool> {
    if let Ok(existing) = fs::read(path)
        && existing == content
    {
        return Ok(false);
    }

    let parent = path
        .parent()
        .context("resolve destination file parent directory")?;
    fs::create_dir_all(parent)
        .with_context(|| format!("create destination directory {}", parent.display()))?;
    fs::write(path, content).with_context(|| format!("write file {}", path.display()))?;
    Ok(true)
}

fn ensure_fig_repo_dir() -> Result<PathBuf> {
    let home = home_dir()?;
    let default_dir = home.join(".fig").join("autocomplete");
    let fallback_dir = home.join(".fig").join(".fig").join("autocomplete");

    let env_override = std::env::var_os("FIG_AUTOCOMPLETE_DIR");
    let mut repo_dir = env_override
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(|| default_dir.clone());

    if repo_dir.is_dir() {
        return Ok(repo_dir);
    }

    if !command_in_path("npx") {
        bail!(
            "Fig autocomplete repo not found at {} and npx is required to initialize it",
            repo_dir.display()
        );
    }

    let mut init_dir = repo_dir
        .parent()
        .context("resolve Fig autocomplete repository parent directory")?;
    if env_override.is_none() && repo_dir == default_dir {
        init_dir = &home;
    }
    fs::create_dir_all(init_dir)
        .with_context(|| format!("create Fig parent directory {}", init_dir.display()))?;

    run_command(
        Command::new("npx")
            .arg("@withfig/autocomplete-tools@latest")
            .arg("init")
            .current_dir(init_dir),
        "initialize Fig autocomplete repository",
    )?;

    if repo_dir.is_dir() {
        return Ok(repo_dir);
    }

    if env_override.is_none() && fallback_dir.is_dir() {
        repo_dir = fallback_dir;
        return Ok(repo_dir);
    }

    bail!(
        "failed to initialize Fig autocomplete repository at {}",
        repo_dir.display()
    )
}

fn command_in_path(command: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| dir.join(command).is_file())
}

fn run_command(command: &mut Command, action: &str) -> Result<()> {
    let status = command
        .status()
        .with_context(|| format!("{}: start command", action))?;
    if status.success() {
        return Ok(());
    }

    bail!("{}: command exited with {}", action, status)
}

fn ensure_interactive_terminal() -> Result<()> {
    if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
        return Ok(());
    }

    bail!("interactive init requires a terminal; use --non-interactive with explicit flags")
}

fn home_dir() -> Result<PathBuf> {
    let home = std::env::var_os("HOME").context("HOME is not set")?;
    Ok(PathBuf::from(home))
}

#[derive(Clone, Debug)]
struct PathChoice {
    label: String,
    path: PathBuf,
}

impl fmt::Display for PathChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.label)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::EnvGuard;

    #[test]
    fn hooks_path_for_codex_resolves_global_and_local() {
        let mut env = EnvGuard::new("init-hooks-codex-paths");
        env.set_temp_home();
        let cwd = env.temp_dir().join("project");
        fs::create_dir_all(&cwd).expect("create cwd");
        let previous_cwd = std::env::current_dir().expect("current cwd");
        struct CwdGuard(PathBuf);
        impl Drop for CwdGuard {
            fn drop(&mut self) {
                let _ = std::env::set_current_dir(&self.0);
            }
        }
        let _cwd_guard = CwdGuard(previous_cwd);
        std::env::set_current_dir(&cwd).expect("set cwd");

        let global = hooks_config_path(InitTool::Codex, InitScope::Global).expect("global path");
        let local = hooks_config_path(InitTool::Codex, InitScope::Local).expect("local path");

        assert_eq!(
            global,
            env.temp_dir()
                .join("home")
                .join(".codex")
                .join("hooks.json")
        );
        let cwd_resolved = std::env::current_dir().expect("resolved cwd");
        assert_eq!(local, cwd_resolved.join(".codex").join("hooks.json"));
    }

    #[test]
    fn hooks_path_for_cursor_resolves_global_and_local() {
        let mut env = EnvGuard::new("init-hooks-cursor-paths");
        let home = env.set_temp_home();
        let cwd = env.temp_dir().join("project");
        fs::create_dir_all(&cwd).expect("create cwd");
        let previous_cwd = std::env::current_dir().expect("current cwd");
        struct CwdGuard(PathBuf);
        impl Drop for CwdGuard {
            fn drop(&mut self) {
                let _ = std::env::set_current_dir(&self.0);
            }
        }
        let _cwd_guard = CwdGuard(previous_cwd);
        std::env::set_current_dir(&cwd).expect("set cwd");

        let global = hooks_config_path(InitTool::Cursor, InitScope::Global).expect("global path");
        let local = hooks_config_path(InitTool::Cursor, InitScope::Local).expect("local path");

        assert_eq!(global, home.join(".cursor").join("hooks.json"));
        let cwd_resolved = std::env::current_dir().expect("resolved cwd");
        assert_eq!(local, cwd_resolved.join(".cursor").join("hooks.json"));
    }

    #[test]
    fn ensure_claude_hooks_is_idempotent() {
        let mut root = json!({});

        let first = ensure_claude_hooks(&mut root).expect("first ensure");
        let second = ensure_claude_hooks(&mut root).expect("second ensure");

        assert!(first);
        assert!(!second);

        let hooks = root
            .get("hooks")
            .and_then(Value::as_object)
            .expect("hooks object");
        let submit = hooks
            .get("UserPromptSubmit")
            .and_then(Value::as_array)
            .expect("submit array");
        assert_eq!(submit.len(), 1);
        let permission_request = hooks
            .get("PermissionRequest")
            .and_then(Value::as_array)
            .expect("permission request array");
        assert_eq!(permission_request.len(), 1);
        let notification = hooks
            .get("Notification")
            .and_then(Value::as_array)
            .expect("notification array");
        assert_eq!(notification.len(), 2);
        assert_eq!(
            notification[0].get("matcher").and_then(Value::as_str),
            Some("permission_prompt|elicitation_dialog")
        );
        assert_eq!(
            notification[1].get("matcher").and_then(Value::as_str),
            Some("idle_prompt")
        );
    }

    #[test]
    fn ensure_kiro_hooks_is_idempotent() {
        let mut root = json!({});

        let first = ensure_kiro_hooks(&mut root).expect("first ensure");
        let second = ensure_kiro_hooks(&mut root).expect("second ensure");

        assert!(first);
        assert!(!second);

        let hooks = root
            .get("hooks")
            .and_then(Value::as_object)
            .expect("hooks object");
        let stop = hooks
            .get("stop")
            .and_then(Value::as_array)
            .expect("stop array");
        assert_eq!(stop.len(), 1);
        let pre_tool = hooks
            .get("preToolUse")
            .and_then(Value::as_array)
            .expect("preToolUse array");
        assert_eq!(pre_tool.len(), 1);
        assert_eq!(
            pre_tool[0].get("command").and_then(Value::as_str),
            Some(BLOCKED_HOOK_COMMAND)
        );
    }

    #[test]
    fn ensure_cursor_hooks_is_idempotent() {
        let mut root = json!({});

        let first = ensure_cursor_hooks(&mut root).expect("first ensure");
        let second = ensure_cursor_hooks(&mut root).expect("second ensure");

        assert!(first);
        assert!(!second);

        let version = root
            .get("version")
            .and_then(Value::as_i64)
            .expect("version");
        assert_eq!(version, 1);

        let hooks = root
            .get("hooks")
            .and_then(Value::as_object)
            .expect("hooks object");
        let submit = hooks
            .get("beforeSubmitPrompt")
            .and_then(Value::as_array)
            .expect("beforeSubmitPrompt array");
        assert_eq!(submit.len(), 1);
        let before_shell = hooks
            .get("beforeShellExecution")
            .and_then(Value::as_array)
            .expect("beforeShellExecution array");
        assert_eq!(before_shell.len(), 1);
        assert_eq!(
            before_shell[0].get("command").and_then(Value::as_str),
            Some(BLOCKED_HOOK_COMMAND)
        );
    }

    #[test]
    fn ensure_codex_hooks_is_idempotent() {
        let mut root = json!({});

        let first = ensure_codex_hooks(&mut root).expect("first ensure");
        let second = ensure_codex_hooks(&mut root).expect("second ensure");

        assert!(first);
        assert!(!second);

        let hooks = root
            .get("hooks")
            .and_then(Value::as_object)
            .expect("hooks object");
        let session_start = hooks
            .get("SessionStart")
            .and_then(Value::as_array)
            .expect("session start array");
        assert_eq!(session_start.len(), 1);
        assert_eq!(
            session_start[0].get("matcher").and_then(Value::as_str),
            Some("startup|resume|clear")
        );
        assert_eq!(
            session_start[0]
                .get("hooks")
                .and_then(Value::as_array)
                .and_then(|hooks| hooks.first())
                .and_then(|hook| hook.get("command"))
                .and_then(Value::as_str),
            Some(IDLE_HOOK_COMMAND)
        );
        let submit = hooks
            .get("UserPromptSubmit")
            .and_then(Value::as_array)
            .expect("submit array");
        assert_eq!(submit.len(), 1);
        let permission_request = hooks
            .get("PermissionRequest")
            .and_then(Value::as_array)
            .expect("permission request array");
        assert_eq!(permission_request.len(), 1);
        assert_eq!(
            permission_request[0]
                .get("hooks")
                .and_then(Value::as_array)
                .and_then(|hooks| hooks.first())
                .and_then(|hook| hook.get("command"))
                .and_then(Value::as_str),
            Some(BLOCKED_HOOK_COMMAND)
        );
        let post_tool = hooks
            .get("PostToolUse")
            .and_then(Value::as_array)
            .expect("post tool array");
        assert_eq!(post_tool.len(), 1);
        let stop = hooks
            .get("Stop")
            .and_then(Value::as_array)
            .expect("stop array");
        assert_eq!(stop.len(), 1);
    }

    #[test]
    fn write_file_if_changed_skips_unchanged() {
        let env = EnvGuard::new("init-write-file-if-changed");
        let path = env.temp_dir().join("file.txt");

        let first = write_file_if_changed(&path, b"hello").expect("first write");
        let second = write_file_if_changed(&path, b"hello").expect("second write");

        assert!(first);
        assert!(!second);
    }

    #[test]
    fn normalize_user_paths_deduplicates_and_resolves_relative_paths() {
        let env = EnvGuard::new("init-normalize-paths");
        let cwd = env.temp_dir().join("project");
        fs::create_dir_all(&cwd).expect("create cwd");

        let paths = vec![
            PathBuf::from(".kiro/agents/a.json"),
            PathBuf::from(".kiro/agents/a.json"),
            PathBuf::from("/tmp/absolute.json"),
        ];

        let normalized = normalize_user_paths_from(paths, &cwd).expect("normalize");
        assert_eq!(normalized.len(), 2);
        assert_eq!(normalized[0], cwd.join(".kiro/agents/a.json"));
        assert_eq!(normalized[1], PathBuf::from("/tmp/absolute.json"));
    }

    #[test]
    fn absolutize_from_keeps_absolute_and_resolves_relative() {
        let cwd = PathBuf::from("/tmp/root");
        assert_eq!(
            absolutize_from(PathBuf::from("a/b.json"), &cwd),
            PathBuf::from("/tmp/root/a/b.json")
        );
        assert_eq!(
            absolutize_from(PathBuf::from("/etc/test.json"), &cwd),
            PathBuf::from("/etc/test.json")
        );
    }

    #[test]
    fn resolve_kiro_hook_paths_non_interactive_uses_override_directory() {
        let env = EnvGuard::new("init-kiro-dir-override");
        let override_dir = env.temp_dir().join("custom").join("agents");
        let paths =
            resolve_kiro_hook_paths(InitScope::Local, Some(override_dir.clone()), None, true)
                .expect("resolve paths");
        assert_eq!(paths, vec![override_dir.join("jkl.json")]);
    }

    #[test]
    fn resolve_cursor_hook_paths_uses_explicit_paths() {
        let env = EnvGuard::new("init-cursor-path-override");
        let cwd = env.temp_dir().join("project");
        fs::create_dir_all(&cwd).expect("create cwd");
        let explicit = cwd.join(".cursor").join("dev-hooks.json");

        let resolved = resolve_cursor_hook_paths(InitScope::Local, Some(vec![explicit.clone()]))
            .expect("resolve cursor paths");
        assert_eq!(resolved, vec![explicit]);
    }

    #[test]
    fn resolve_codex_hook_paths_uses_explicit_paths() {
        let env = EnvGuard::new("init-codex-path-override");
        let cwd = env.temp_dir().join("project");
        fs::create_dir_all(&cwd).expect("create cwd");
        let explicit = cwd.join(".codex").join("dev-hooks.json");

        let resolved = resolve_codex_hook_paths(InitScope::Local, Some(vec![explicit.clone()]))
            .expect("resolve codex paths");
        assert_eq!(resolved, vec![explicit]);
    }

    #[test]
    fn render_prompts_for_codex_hooks_includes_supported_config() {
        let rendered = render_prompts(Some(InitTool::Codex), Some(InitPromptOption::Hooks))
            .expect("render prompts");
        assert!(rendered.contains("Codex"));
        assert!(rendered.contains(".codex/hooks.json"));
        assert!(rendered.contains("~/.codex/hooks.json"));
        assert!(rendered.contains("SessionStart"));
        assert!(rendered.contains("startup|resume|clear"));
        assert!(rendered.contains("UserPromptSubmit"));
        assert!(rendered.contains("PermissionRequest"));
        assert!(rendered.contains("PostToolUse"));
        assert!(rendered.contains("Stop"));
    }

    #[test]
    fn render_prompts_for_codex_includes_all_supported_sections() {
        let rendered = render_prompts(Some(InitTool::Codex), None).expect("render prompts");
        assert!(rendered.contains("Hooks"));
        assert!(rendered.contains("AGENTS.md"));
        assert!(rendered.contains("tmux.conf"));
    }

    #[test]
    fn render_hooks_prompt_reuses_existing_hook_commands() {
        let rendered = render_prompts(Some(InitTool::Claude), Some(InitPromptOption::Hooks))
            .expect("render hooks");
        assert!(rendered.contains("UserPromptSubmit"));
        assert!(rendered.contains("--status working"));
        assert!(rendered.contains("PermissionRequest"));
        assert!(rendered.contains("permission_prompt|elicitation_dialog"));
        assert!(rendered.contains("idle_prompt"));
        assert!(rendered.contains("--status blocked"));
        assert!(rendered.contains("--status idle"));
        assert!(rendered.contains(".claude/settings.local.json"));
        assert!(rendered.contains("~/.claude/settings.json"));
    }

    #[test]
    fn absolutize_from_expands_tilde_paths() {
        let cwd = PathBuf::from("/tmp/root");
        let home = PathBuf::from("/home/tester");
        assert_eq!(
            absolutize_from_with_home(PathBuf::from("~"), &cwd, Some(&home)),
            PathBuf::from("/home/tester")
        );
        assert_eq!(
            absolutize_from_with_home(PathBuf::from("~/.kiro/agents"), &cwd, Some(&home)),
            PathBuf::from("/home/tester/.kiro/agents")
        );
    }

    #[test]
    fn directory_completer_suggests_matching_directories() {
        let env = EnvGuard::new("init-dir-completer");
        let root = env.temp_dir().join("work");
        let home = env.temp_dir().join("home");
        fs::create_dir_all(root.join("alpha")).expect("create alpha");
        fs::create_dir_all(root.join("alpine")).expect("create alpine");
        fs::create_dir_all(root.join("beta")).expect("create beta");
        fs::create_dir_all(home.join(".kiro").join("agents")).expect("create home kiro");
        fs::write(root.join("almanac.json"), "{}").expect("create file");

        let completer = DirectoryCompleter;
        assert_eq!(
            completer.suggestions_for("al", &root, Some(&home)),
            vec!["alpha/".to_string(), "alpine/".to_string()]
        );
        assert_eq!(
            completer.suggestions_for("~/.kiro/", &root, Some(&home)),
            vec!["~/.kiro/agents/".to_string()]
        );
    }

    #[test]
    fn format_line_diff_renders_added_and_changed_lines() {
        let before = "{\n  \"name\": \"dev\"\n}";
        let after = "{\n  \"name\": \"dev\",\n  \"hooks\": {}\n}";
        let diff = format_line_diff(before, after);
        assert!(diff.contains("-   \"name\": \"dev\""));
        assert!(diff.contains("+   \"name\": \"dev\","));
        assert!(diff.contains("+   \"hooks\": {}"));
        assert!(format_line_diff(after, after).is_empty());
    }

    #[test]
    fn render_agents_prompt_uses_append_instructions_and_tmux_identifiers() {
        let rendered = render_prompts(Some(InitTool::Codex), Some(InitPromptOption::AgentsMd))
            .expect("render agents prompt");
        assert!(!rendered.contains("AGENTS.md\n\nProviders:"));
        assert!(!rendered.contains("Providers:"));
        assert!(rendered.starts_with("## jkl"));
        assert!(rendered.contains("$(tmux display-message -p '#{pane_id}')"));
        assert!(rendered.contains("--pane-id"));
        assert!(rendered.contains("--context \"triage auth bug\""));
        assert!(rendered.contains("keep it under 10 words"));
    }
}
