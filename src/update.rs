use anyhow::{Context, Result, bail};
use self_update::backends::github::ReleaseList;
use self_update::update::Release;
use std::fs;
use std::io::{self, IsTerminal};

const REPO_OWNER: &str = "cruzluna";
const REPO_NAME: &str = "jkl-2";
const BIN_NAME: &str = "jkl";
const WORKING_HOOK_COMMAND: &str = "[ -n \"$TMUX\" ] || exit 0; jkl upsert \"$(tmux display-message -p '#S')\" --session-id \"$(tmux display-message -p '#{session_id}')\" --pane-id \"$(tmux display-message -p '#{pane_id}')\" --status working";
const BLOCKED_HOOK_COMMAND: &str = "[ -n \"$TMUX\" ] || exit 0; jkl upsert \"$(tmux display-message -p '#S')\" --session-id \"$(tmux display-message -p '#{session_id}')\" --pane-id \"$(tmux display-message -p '#{pane_id}')\" --status blocked";
const IDLE_HOOK_COMMAND: &str = "[ -n \"$TMUX\" ] || exit 0; jkl upsert \"$(tmux display-message -p '#S')\" --session-id \"$(tmux display-message -p '#{session_id}')\" --pane-id \"$(tmux display-message -p '#{pane_id}')\" --status idle";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateChannel {
    Stable,
    PreRelease,
    DevPreview,
}

impl UpdateChannel {
    fn tag_fragment(self) -> Option<&'static str> {
        match self {
            Self::Stable => None,
            Self::PreRelease => Some("-rc."),
            Self::DevPreview => Some("-dev."),
        }
    }

    fn not_found_error(self) -> &'static str {
        match self {
            Self::Stable => "stable channel does not use tag filtering",
            Self::PreRelease => "no rc prerelease tags found",
            Self::DevPreview => "no dev preview tags found",
        }
    }

    fn context_label(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::PreRelease => "rc prerelease",
            Self::DevPreview => "dev preview",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct UpdateConfig {
    repo_owner: &'static str,
    repo_name: &'static str,
    bin_name: &'static str,
}

fn update_config() -> UpdateConfig {
    UpdateConfig {
        repo_owner: REPO_OWNER,
        repo_name: REPO_NAME,
        bin_name: BIN_NAME,
    }
}

fn detect_target() -> String {
    self_update::get_target().to_string()
}

fn archive_name(target: &str, identifier: Option<&str>) -> String {
    match identifier {
        Some(identifier) => format!("{BIN_NAME}-{target}-{identifier}.tar.gz"),
        None => format!("{BIN_NAME}-{target}.tar.gz"),
    }
}

fn parse_os_release_value(contents: &str, key: &str) -> Option<String> {
    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((line_key, raw_value)) = line.split_once('=') else {
            continue;
        };
        if line_key != key {
            continue;
        }
        return Some(raw_value.trim().trim_matches('"').to_string());
    }
    None
}

fn is_amazon_linux_2_from_os_release(contents: &str) -> bool {
    let id = parse_os_release_value(contents, "ID");
    let version_id = parse_os_release_value(contents, "VERSION_ID");
    matches!(id.as_deref(), Some("amzn"))
        && version_id
            .as_deref()
            .is_some_and(|version| version == "2" || version.starts_with("2."))
}

fn is_amazon_linux_2() -> bool {
    if let Ok(os_release) = fs::read_to_string("/etc/os-release")
        && is_amazon_linux_2_from_os_release(&os_release)
    {
        return true;
    }

    if let Ok(system_release) = fs::read_to_string("/etc/system-release") {
        let lower = system_release.to_ascii_lowercase();
        return lower.contains("amazon linux") && lower.contains("release 2");
    }

    false
}

fn detect_asset_identifier_for(target: &str, amazon_linux_2: bool) -> Option<&'static str> {
    if amazon_linux_2 && target.ends_with("unknown-linux-gnu") {
        return Some("al2");
    }
    None
}

fn detect_asset_identifier(target: &str) -> Option<&'static str> {
    detect_asset_identifier_for(target, is_amazon_linux_2())
}

fn normalize_version(version: &str) -> &str {
    let version = version
        .strip_prefix("v.")
        .or_else(|| version.strip_prefix('v'))
        .unwrap_or(version);
    version.strip_prefix('.').unwrap_or(version)
}

fn release_tag(version: &str) -> String {
    if version.starts_with('v') {
        version.to_string()
    } else {
        format!("v{version}")
    }
}

fn select_latest_stable_release(releases: &[Release]) -> Option<&Release> {
    releases
        .iter()
        .find(|release| !normalize_version(&release.version).contains('-'))
}

fn fetch_releases(
    config: &UpdateConfig,
    target: Option<&str>,
    identifier: Option<&str>,
) -> Result<Vec<Release>> {
    let mut builder = ReleaseList::configure();
    builder
        .repo_owner(config.repo_owner)
        .repo_name(config.repo_name);
    if let Some(target) = target {
        builder.with_target(target);
    }

    let releases = builder.build()?.fetch()?;
    Ok(filter_releases_for_identifier(releases, target, identifier))
}

fn find_latest_stable_release(
    config: &UpdateConfig,
    target: Option<&str>,
    identifier: Option<&str>,
) -> Result<Release> {
    let releases = fetch_releases(config, target, identifier)?;
    select_latest_stable_release(&releases)
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("no stable release tags found"))
}

fn select_channel_tag(releases: &[Release], channel: UpdateChannel) -> Option<String> {
    let fragment = channel.tag_fragment()?;
    releases
        .iter()
        .find(|release| release.version.contains(fragment))
        .map(|release| release_tag(&release.version))
}

fn filter_releases_for_identifier(
    releases: Vec<Release>,
    target: Option<&str>,
    identifier: Option<&str>,
) -> Vec<Release> {
    if let (Some(target), Some(identifier)) = (target, identifier) {
        return releases
            .into_iter()
            .filter(|release| release.asset_for(target, Some(identifier)).is_some())
            .collect();
    }
    releases
}

fn find_channel_tag(
    config: &UpdateConfig,
    target: Option<&str>,
    identifier: Option<&str>,
    channel: UpdateChannel,
) -> Result<String> {
    if channel == UpdateChannel::Stable {
        bail!("{}", channel.not_found_error());
    }

    let releases = fetch_releases(config, target, identifier)?;
    select_channel_tag(&releases, channel).ok_or_else(|| anyhow::anyhow!(channel.not_found_error()))
}

pub fn run(channel: UpdateChannel) -> Result<()> {
    let config = update_config();
    let current_version = self_update::cargo_crate_version!();
    let target = detect_target();
    let asset_identifier = detect_asset_identifier(&target);
    let mut builder = self_update::backends::github::Update::configure();
    builder
        .repo_owner(config.repo_owner)
        .repo_name(config.repo_name)
        .bin_name(config.bin_name)
        .show_download_progress(true)
        .current_version(current_version)
        .target(&target);
    if let Some(identifier) = asset_identifier {
        builder.identifier(identifier);
    }

    if let Some(identifier) = asset_identifier {
        log::info!(
            "self-update target={} identifier={} expected_asset={}",
            target,
            identifier,
            archive_name(&target, Some(identifier))
        );
    } else {
        log::info!(
            "self-update target={} expected_asset={}",
            target,
            archive_name(&target, None)
        );
    }

    if channel == UpdateChannel::Stable {
        let latest_release =
            find_latest_stable_release(&config, Some(target.as_str()), asset_identifier)
                .context("find latest stable release")?;
        let latest_version = normalize_version(&latest_release.version);
        if !self_update::version::bump_is_greater(current_version, latest_version)
            .context("compare current version with latest stable release")?
        {
            log::info!("already up-to-date");
            print_post_update_notes();
            return Ok(());
        }

        if latest_release.version.starts_with('.') {
            builder.target_version_tag(&release_tag(&latest_release.version));
        }
    } else {
        let tag = find_channel_tag(&config, Some(target.as_str()), asset_identifier, channel)
            .with_context(|| format!("find {} tag", channel.context_label()))?;
        builder.target_version_tag(&tag);
    }

    let status = builder
        .build()
        .context("configure self-update")?
        .update()
        .context("perform self-update")?;

    if status.updated() {
        log::info!("updated to {}", normalize_version(status.version()));
    } else {
        log::info!("already up-to-date");
    }

    print_post_update_notes();

    Ok(())
}

fn tty_emphasis() -> (&'static str, &'static str, &'static str, &'static str) {
    if io::stdout().is_terminal() {
        (
            "\x1b[38;5;214m", // accent (matches install.sh ORANGE)
            "\x1b[1m",
            "\x1b[2m",
            "\x1b[0m",
        )
    } else {
        ("", "", "", "")
    }
}

fn print_post_update_notes() {
    let (accent, bold, dim, reset) = tty_emphasis();
    const RULE: &str = "──────────────────────────────────────────────────────────────";

    println!();
    println!("{dim}{RULE}{reset}");
    println!("{accent}{bold} ✨Next steps ✨{reset}");
    println!("{dim}{RULE}{reset}");
    println!();
    println!("{dim}Tip:{reset} run `jkl init prompts` anytime to print this block again.");
    println!();

    println!("{accent}▸{reset} {bold}Claude Code hooks{reset}");
    println!(
        "    {dim}Paste into Claude Code so the current pane is \"working\" while you prompt, \"blocked\" for permission/user prompts, and \"idle\" when Claude stops.{reset}"
    );
    println!("    {dim}UserPromptSubmit:{reset}");
    println!("        {WORKING_HOOK_COMMAND}");
    println!("    {dim}PermissionRequest / Notification permission prompts:{reset}");
    println!("        {BLOCKED_HOOK_COMMAND}");
    println!("    {dim}Notification idle prompts:{reset}");
    println!("        {IDLE_HOOK_COMMAND}");
    println!("    {dim}Stop:{reset}");
    println!("        {IDLE_HOOK_COMMAND}");
    println!();

    println!("{accent}▸{reset} {bold}Kiro CLI hooks{reset}");
    println!("    {dim}Paste into Kiro CLI for working / blocked / idle behavior.{reset}");
    println!("    {dim}userPromptSubmit:{reset}");
    println!("        {WORKING_HOOK_COMMAND}");
    println!("    {dim}preToolUse:{reset}");
    println!("        {BLOCKED_HOOK_COMMAND}");
    println!("    {dim}postToolUse:{reset}");
    println!("        {WORKING_HOOK_COMMAND}");
    println!("    {dim}stop:{reset}");
    println!("        {IDLE_HOOK_COMMAND}");
    println!();

    println!("{accent}▸{reset} {bold}Codex hooks{reset}");
    println!("    {dim}Paste into Codex to have it set up the hooks for you:{reset}");
    println!(
        "        Set up jkl status hooks for Codex by running `jkl init hooks --tool codex --scope global --non-interactive`, then remind me to run /hooks to review and trust them."
    );
    println!(
        "    {dim}Or run the CLI directly, then open /hooks in Codex to review and trust the command hooks:{reset}"
    );
    println!("        jkl init hooks --tool codex --scope global --non-interactive");
    println!(
        "    {dim}Events: SessionStart/Stop = idle, UserPromptSubmit/PostToolUse = working, PermissionRequest = blocked.{reset}"
    );
    println!(
        "    {dim}Note: Esc-interrupted turns do not fire Stop (openai/codex#22858); SessionStart resets to idle on start/resume/clear.{reset}"
    );
    println!();

    println!("{accent}▸{reset} {bold}tmux + TPM{reset}");
    println!("    {dim}Paste into your agent to enable the jkl-2 plugin in ~/.tmux.conf:{reset}");
    println!("        set -g @plugin 'cruzluna/jkl-2'");
    println!("        set -g @jkl_force_bind_keys 'on'");
    println!("        run '~/.tmux/plugins/tpm/tpm'");
    println!(
        "    {dim}Optional — TUI agent view popup size (cells or %; plugin default 40% by 40%):{reset}"
    );
    println!("        set -g @jkl_agent_view_popup_width '80'");
    println!("        set -g @jkl_agent_view_popup_height '20'");
    println!("    {dim}Reload tmux. If TPM has not installed the plugin yet:{reset}");
    println!("        tmux run-shell \"~/.tmux/plugins/tpm/bin/install_plugins\"");
    println!(
        "    {dim}Then open the list with <prefix> f (or your configured agent view key).{reset}"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use self_update::update::ReleaseAsset;

    fn release(version: &str) -> Release {
        Release {
            name: version.to_string(),
            version: version.to_string(),
            date: "2025-01-01T00:00:00Z".to_string(),
            body: None,
            assets: Vec::new(),
        }
    }

    fn release_with_assets(version: &str, asset_names: &[&str]) -> Release {
        Release {
            name: version.to_string(),
            version: version.to_string(),
            date: "2025-01-01T00:00:00Z".to_string(),
            body: None,
            assets: asset_names
                .iter()
                .map(|name| ReleaseAsset {
                    download_url: format!("https://example.com/{name}"),
                    name: (*name).to_string(),
                })
                .collect(),
        }
    }

    #[test]
    fn update_config_sets_repo_fields() {
        let config = update_config();
        assert_eq!(config.repo_owner, REPO_OWNER);
        assert_eq!(config.repo_name, REPO_NAME);
        assert_eq!(config.bin_name, BIN_NAME);
    }

    #[test]
    fn detect_target_matches_self_update_target() {
        assert_eq!(detect_target(), self_update::get_target());
    }

    #[test]
    fn archive_name_uses_bin_and_target() {
        let name = archive_name("x86_64-unknown-linux-gnu", None);
        assert_eq!(name, "jkl-x86_64-unknown-linux-gnu.tar.gz");
    }

    #[test]
    fn archive_name_includes_identifier() {
        let name = archive_name("x86_64-unknown-linux-gnu", Some("al2"));
        assert_eq!(name, "jkl-x86_64-unknown-linux-gnu-al2.tar.gz");
    }

    #[test]
    fn parse_os_release_value_reads_quoted_values() {
        let os_release = r#"
ID="amzn"
VERSION_ID="2.0.20240101"
"#;
        assert_eq!(
            parse_os_release_value(os_release, "ID").as_deref(),
            Some("amzn")
        );
        assert_eq!(
            parse_os_release_value(os_release, "VERSION_ID").as_deref(),
            Some("2.0.20240101")
        );
    }

    #[test]
    fn parse_os_release_value_returns_none_when_key_missing() {
        let os_release = "ID=ubuntu\nVERSION_ID=24.04\n";
        assert_eq!(parse_os_release_value(os_release, "NAME"), None);
    }

    #[test]
    fn is_amazon_linux_2_from_os_release_matches_amzn2() {
        let os_release = r#"
ID="amzn"
VERSION_ID="2"
"#;
        assert!(is_amazon_linux_2_from_os_release(os_release));
    }

    #[test]
    fn is_amazon_linux_2_from_os_release_matches_amzn2_patch() {
        let os_release = r#"
ID=amzn
VERSION_ID=2.0.20240101
"#;
        assert!(is_amazon_linux_2_from_os_release(os_release));
    }

    #[test]
    fn is_amazon_linux_2_from_os_release_rejects_other_versions() {
        let os_release = r#"
ID=amzn
VERSION_ID=2023
"#;
        assert!(!is_amazon_linux_2_from_os_release(os_release));
    }

    #[test]
    fn detect_asset_identifier_for_linux_gnu_on_amazon_linux_2() {
        let identifier = detect_asset_identifier_for("x86_64-unknown-linux-gnu", true);
        assert_eq!(identifier, Some("al2"));
    }

    #[test]
    fn detect_asset_identifier_for_non_amazon_linux_2_or_non_gnu() {
        assert_eq!(
            detect_asset_identifier_for("x86_64-unknown-linux-gnu", false),
            None
        );
        assert_eq!(
            detect_asset_identifier_for("x86_64-unknown-linux-musl", true),
            None
        );
    }

    #[test]
    fn filter_releases_for_identifier_keeps_only_matching_assets() {
        let releases = vec![
            release_with_assets("0.2.0-rc.1", &["jkl-x86_64-unknown-linux-gnu.tar.gz"]),
            release_with_assets("0.2.0-rc.2", &["jkl-x86_64-unknown-linux-gnu-al2.tar.gz"]),
        ];
        let filtered =
            filter_releases_for_identifier(releases, Some("x86_64-unknown-linux-gnu"), Some("al2"));
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].version, "0.2.0-rc.2");
    }

    #[test]
    fn filter_releases_for_identifier_is_noop_without_identifier() {
        let releases = vec![
            release_with_assets("0.2.0-rc.1", &["jkl-x86_64-unknown-linux-gnu.tar.gz"]),
            release_with_assets("0.2.0-rc.2", &["jkl-x86_64-unknown-linux-gnu-al2.tar.gz"]),
        ];
        let filtered =
            filter_releases_for_identifier(releases, Some("x86_64-unknown-linux-gnu"), None);
        assert_eq!(filtered.len(), 2);
    }

    #[test]
    fn normalize_version_supports_v_dot_and_v_prefixes() {
        assert_eq!(normalize_version("v.0.1.5"), "0.1.5");
        assert_eq!(normalize_version("v0.1.5"), "0.1.5");
        assert_eq!(normalize_version(".0.1.5"), "0.1.5");
    }

    #[test]
    fn select_latest_stable_release_skips_prereleases() {
        let releases = vec![release(".0.2.0-rc.1"), release(".0.1.9"), release("0.1.8")];
        let stable = select_latest_stable_release(&releases).expect("stable release");
        assert_eq!(stable.version, ".0.1.9");
    }

    #[test]
    fn select_channel_tag_preserves_v_dot_prefix() {
        let releases = vec![release(".0.2.0-rc.1")];
        let tag = select_channel_tag(&releases, UpdateChannel::PreRelease);
        assert_eq!(tag.as_deref(), Some("v.0.2.0-rc.1"));
    }

    #[test]
    fn select_channel_tag_with_identifier_filter_picks_matching_release() {
        let releases = vec![
            release_with_assets("0.2.0-rc.1", &["jkl-x86_64-unknown-linux-gnu.tar.gz"]),
            release_with_assets("0.2.0-rc.2", &["jkl-x86_64-unknown-linux-gnu-al2.tar.gz"]),
        ];
        let filtered =
            filter_releases_for_identifier(releases, Some("x86_64-unknown-linux-gnu"), Some("al2"));
        let tag = select_channel_tag(&filtered, UpdateChannel::PreRelease);
        assert_eq!(tag.as_deref(), Some("v0.2.0-rc.2"));
    }

    #[test]
    fn select_channel_tag_picks_rc_release() {
        let releases = vec![release("0.1.0"), release("0.2.0-rc.1")];
        let tag = select_channel_tag(&releases, UpdateChannel::PreRelease);
        assert_eq!(tag.as_deref(), Some("v0.2.0-rc.1"));
    }

    #[test]
    fn select_channel_tag_picks_dev_release() {
        let releases = vec![release("0.1.0-rc.1"), release("0.2.0-dev.12.abcd123")];
        let tag = select_channel_tag(&releases, UpdateChannel::DevPreview);
        assert_eq!(tag.as_deref(), Some("v0.2.0-dev.12.abcd123"));
    }

    #[test]
    fn select_channel_tag_returns_none_when_missing() {
        let releases = vec![release("0.1.0"), release("0.2.0")];
        let tag = select_channel_tag(&releases, UpdateChannel::PreRelease);
        assert!(tag.is_none());
    }

    #[test]
    fn normalize_version_supports_v_dot_and_v_prefixes() {
        assert_eq!(normalize_version("v.0.1.5"), "0.1.5");
        assert_eq!(normalize_version("v0.1.5"), "0.1.5");
        assert_eq!(normalize_version(".0.1.5"), "0.1.5");
        assert_eq!(normalize_version("0.1.5"), "0.1.5");
    }

    #[test]
    fn select_latest_stable_release_skips_prereleases() {
        let releases = vec![release(".0.2.0-rc.1"), release(".0.1.9"), release("0.1.8")];
        let stable = select_latest_stable_release(&releases).expect("stable release");
        assert_eq!(stable.version, ".0.1.9");
    }

    #[test]
    fn select_channel_tag_preserves_v_dot_prefix() {
        let releases = vec![release(".0.2.0-rc.1")];
        let tag = select_channel_tag(&releases, UpdateChannel::PreRelease);
        assert_eq!(tag.as_deref(), Some("v.0.2.0-rc.1"));
    }

    #[test]
    fn select_channel_tag_returns_none_for_stable() {
        let releases = vec![release("0.1.0"), release("0.2.0-rc.1")];
        let tag = select_channel_tag(&releases, UpdateChannel::Stable);
        assert!(tag.is_none());
    }
}
