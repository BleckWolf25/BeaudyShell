//! @file `meta.rs`
//!
//! @version 0.2.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Built-in `beaudy:` meta-commands intercepted before any `PTY` dispatch.
//!
//! @description
//! The cockpit already swallowed `clear` and `cls`, but every other housekeeping
//! task had to be spelled out to a shell. [`CockpitState::run_meta_command`] gives
//! the prompt a reserved `beaudy:` namespace: those lines are answered locally and
//! rendered as an ordinary block, so help, session state, and configuration are
//! one keystroke away without spawning a process. Anything that does not carry the
//! prefix still falls through to the active backend untouched.
//!
//! @since 17/12/2026
//! @updated 18/12/2026

// ---------- IMPORTS
use super::CockpitState;
use crate::config::{MAX_FONT_SIZE, MIN_FONT_SIZE, config_file_path};
use crate::theme::Typography;

// ---------- CONSTANTS
/// Prefix marking a prompt line as a built-in command instead of shell input.
pub const META_PREFIX: &str = "beaudy:";

/// Built-in signatures listed by `beaudy:help`, as `(usage, description)`.
const BUILTINS: &[(&str, &str)] = &[
    (
        "beaudy:help [command]",
        "List every built-in, or show usage for one",
    ),
    (
        "beaudy:session",
        "Snapshot the focused tab: backend, directory, branch, blocks",
    ),
    (
        "beaudy:config",
        "Show the effective configuration and its file path",
    ),
    (
        "beaudy:theme [size]",
        "Show or set the session base font size (8-32)",
    ),
    ("beaudy:version", "Print the BeaudyShell version"),
];

/// Keyboard shortcuts shared by `beaudy:help` and the empty-state card.
pub(crate) const SHORTCUTS: &[(&str, &str)] = &[
    ("Ctrl+T", "New tab"),
    ("Ctrl+Shift+W", "Close focused tab"),
    ("Ctrl+Tab", "Next tab"),
    ("Ctrl+Shift+Tab", "Previous tab"),
    ("Ctrl+1..9", "Switch backend pill"),
    ("Ctrl+R", "History search"),
    ("Ctrl+P", "Pin focused block"),
    ("Ctrl+E", "Expand focused block"),
    ("Ctrl+Up/Down", "Focus blocks"),
    ("Ctrl+Shift+C", "Copy stdout"),
    ("Ctrl+C", "Interrupt running"),
    ("Ctrl+A/V", "Select all / paste"),
    ("Ctrl+Enter", "Cross-backend route"),
    ("clear / cls", "Clear the block stream"),
];

// ---------- METHODS
impl CockpitState {
    /// Runs `raw` when it carries the [`META_PREFIX`], returning the rendered response.
    ///
    /// Returns `None` for ordinary input so [`Self::submit_command`] can hand it to
    /// a shell. The prefix match is case-insensitive because the prompt is the one
    /// place users type free-form text. Built-in blocks deliberately skip the
    /// `SQLite` history: they are cockpit actions, not commands a shell executed.
    pub(super) fn run_meta_command(&mut self, raw: &str) -> Option<String> {
        if !is_meta_line(raw) {
            return None;
        }
        let rest = raw.get(META_PREFIX.len()..)?;
        let mut words = rest.split_whitespace();
        let name = words.next().unwrap_or("help").to_ascii_lowercase();
        let args: Vec<String> = words.map(str::to_string).collect();
        Some(self.render_meta_command(&name, &args))
    }

    /// Produces the response body for built-in `name` invoked with `args`.
    fn render_meta_command(&mut self, name: &str, args: &[String]) -> String {
        match name {
            "help" | "?" => render_help(args.first().map(String::as_str)),
            "session" => self.render_session(),
            "config" => self.render_config(),
            "theme" => self.render_theme(args),
            "version" => format!("BeaudyShell {}", env!("CARGO_PKG_VERSION")),
            other => format!("beaudy: unknown command `{other}`; run `beaudy:help`"),
        }
    }

    /// Renders a snapshot of the focused tab and its cockpit state.
    fn render_session(&self) -> String {
        let title = self
            .tab_titles
            .get(self.active_tab)
            .map_or_else(|| String::from("(untitled)"), String::clone);
        let branch = self.git_branch.as_deref().unwrap_or("(no git repository)");
        let running = if self.is_running() {
            " (1 running)"
        } else {
            ""
        };
        let tab_no = self.active_tab + 1;
        let tab_count = self.tab_titles.len();
        // `beaudy:session` renders its own block next, so count it too.
        let block_count = self.blocks.len() + 1;
        format!(
            "Session {}\n  Tab          {tab_no} of {tab_count} — {title}\n  Backend      {}\n  Directory    {}\n  Branch       {branch}\n  Blocks       {block_count}{running}\n",
            self.session_id.as_str(),
            self.active_backend.spoken_name(),
            self.cwd_display(),
        )
    }

    /// Renders the effective configuration and the file it is loaded from.
    fn render_config(&self) -> String {
        let path = config_file_path().map_or_else(
            || String::from("(home directory unavailable)"),
            |found| found.display().to_string(),
        );
        let distros = if self.wsl_distros.is_empty() {
            String::from("(none detected)")
        } else {
            self.wsl_distros.join(", ")
        };
        let typo = *self.typography();
        let base = typo.prompt_font_size;
        let backend = self.active_backend.stable_id();
        format!(
            "Configuration\n  File            {path}\n  Base font size  {base}\n  Default backend {backend}\n  WSL distros     {distros}\n"
        )
    }

    /// Shows the live type scale, or applies `beaudy:theme <size>` when given one.
    fn render_theme(&mut self, args: &[String]) -> String {
        let typo = *self.typography();
        let Some(raw) = args.first() else {
            let prompt = typo.prompt_font_size;
            let prompt_lh = typo.prompt_line_height;
            let output = typo.output_font_size;
            let output_lh = typo.output_line_height;
            let meta = typo.metadata_font_size;
            let meta_lh = typo.metadata_line_height;
            return format!(
                "Theme\n  Base font size  {prompt}\n  Prompt line     {prompt} / {prompt_lh}\n  Output line     {output} / {output_lh}\n  Metadata line   {meta} / {meta_lh}\n"
            );
        };

        let Ok(size) = raw.parse::<f32>() else {
            let min = MIN_FONT_SIZE;
            let max = MAX_FONT_SIZE;
            return format!(
                "beaudy: `theme` expects a number between {min} and {max}, got `{raw}`"
            );
        };
        let size = size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        self.set_typography(Typography::from_base_font_size(size));
        format!("Base font size set to {size}")
    }
}

// ---------- FUNCTIONS
/// Renders the built-in index, or the usage line for `topic`.
fn render_help(topic: Option<&str>) -> String {
    let Some(topic) = topic else {
        let mut lines = vec![String::from("Built-in commands")];
        for (usage, desc) in BUILTINS {
            lines.push(format!("  {usage:<24} {desc}"));
        }
        lines.push(String::new());
        lines.push(String::from("Shortcuts"));
        for (keys, desc) in SHORTCUTS {
            lines.push(format!("  {keys:<24} {desc}"));
        }
        return lines.join("\n");
    };

    let needle = format!("{META_PREFIX}{topic}");
    if let Some((usage, desc)) = BUILTINS
        .iter()
        .find(|(usage, _)| usage.split_whitespace().next() == Some(needle.as_str()))
    {
        return format!("{usage}\n    {desc}");
    }
    format!("beaudy: unknown command `{topic}`; run `beaudy:help`")
}

/// Returns `true` when `prompt` carries the [`META_PREFIX`], matched case-insensitively.
pub(super) fn is_meta_line(prompt: &str) -> bool {
    prompt
        .get(..META_PREFIX.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(META_PREFIX))
}

/// Returns the ghost suffix that completes the `beaudy:` line at `cursor_byte`.
///
/// While the command name is the only token every built-in sharing the typed
/// prefix competes, and only the part they still agree on is offered; once `help`
/// carries an argument its topic list completes instead. Matching mirrors
/// [`CockpitState::run_meta_command`] and ignores case, and nothing is offered
/// unless the caret sits at the end of the line, because the ghost is only ever
/// appended there.
pub(super) fn ghost_suffix(prompt: &str, cursor_byte: usize) -> Option<String> {
    if cursor_byte != prompt.len() || !is_meta_line(prompt) {
        return None;
    }
    let rest = prompt.get(META_PREFIX.len()..)?;
    // The name token completes until a space ends it; `help` then hands the
    // completion over to its topic argument.
    let Some(space_at) = rest.find(char::is_whitespace) else {
        return common_suffix(command_names(), rest);
    };
    let (token, tail) = (&rest[..space_at], rest[space_at..].trim_start());
    if !token.eq_ignore_ascii_case("help") || tail.contains(char::is_whitespace) {
        return None;
    }
    common_suffix(command_names(), tail)
}

/// Yields every built-in command name without its `beaudy:` prefix.
///
/// The same list backs `beaudy:help` topics, so completion can never suggest a
/// topic that the help lookup would then reject.
fn command_names() -> impl Iterator<Item = &'static str> {
    BUILTINS.iter().filter_map(|(usage, _)| {
        usage
            .split_whitespace()
            .next()
            .and_then(|head| head.strip_prefix(META_PREFIX))
    })
}

/// Returns the completion shared by every `names` entry extending `typed`.
///
/// A short prefix can still match several names, so only their agreement is
/// offered: a ghost that guessed past it would be rejected by
/// [`CockpitState::run_meta_command`] the moment it is submitted.
fn common_suffix(names: impl IntoIterator<Item = &'static str>, typed: &str) -> Option<String> {
    let mut shared: Option<&str> = None;
    for name in names {
        if name.len() < typed.len() || !name[..typed.len()].eq_ignore_ascii_case(typed) {
            continue;
        }
        shared = Some(shared.map_or(name, |prev| common_prefix(prev, name)));
    }
    shared?
        .get(typed.len()..)
        .filter(|rest| !rest.is_empty())
        .map(ToString::to_string)
}

/// Returns the longest prefix `left` and `right` still share.
fn common_prefix<'a>(left: &'a str, right: &'a str) -> &'a str {
    let shared = left
        .bytes()
        .zip(right.bytes())
        .take_while(|(l, r)| l == r)
        .count();
    left.get(..shared).unwrap_or("")
}

// ---------- TESTS
#[cfg(test)]
mod tests {
    use bs_core::FakeClock;
    use std::sync::Arc;

    use super::{META_PREFIX, ghost_suffix};
    use crate::state::CockpitState;

    /// Builds a cockpit state with `prompt` pre-filled.
    fn state_with_prompt(prompt: &str) -> Result<CockpitState, Box<dyn std::error::Error>> {
        let clock = Arc::new(FakeClock::new(1_000));
        let mut state = CockpitState::new(clock)?;
        for ch in prompt.chars() {
            state.insert_char(ch);
        }
        Ok(state)
    }

    // HAPPY PATH
    #[test]
    fn help_lists_every_builtin_and_shortcut() -> Result<(), Box<dyn std::error::Error>> {
        let mut state = state_with_prompt("beaudy:help")?;
        let response = state
            .run_meta_command("beaudy:help")
            .ok_or("expected meta")?;

        assert!(response.contains("beaudy:session"));
        assert!(response.contains("beaudy:theme [size]"));
        assert!(response.contains("Ctrl+Shift+W"));
        Ok(())
    }

    #[test]
    fn help_topics_resolve_to_a_single_usage_line() -> Result<(), Box<dyn std::error::Error>> {
        let mut state = state_with_prompt("")?;
        let response = state
            .run_meta_command("beaudy:help theme")
            .ok_or("expected meta")?;
        assert!(response.starts_with("beaudy:theme [size]"));
        assert!(!response.contains("Shortcuts"));
        Ok(())
    }

    #[test]
    fn session_and_config_render_current_state() -> Result<(), Box<dyn std::error::Error>> {
        let mut state = state_with_prompt("")?;
        state.set_tabs(vec![String::from("PWSH"), String::from("CMD")], 1);

        let session = state
            .run_meta_command("beaudy:session")
            .ok_or("expected meta")?;
        assert!(session.contains("Tab          2 of 2 — CMD"));

        let config = state
            .run_meta_command("beaudy:config")
            .ok_or("expected meta")?;
        assert!(config.contains("Base font size"));
        assert!(config.contains("WSL distros"));
        Ok(())
    }

    #[test]
    fn theme_reads_then_writes_the_session_font_scale() -> Result<(), Box<dyn std::error::Error>> {
        let mut state = state_with_prompt("")?;
        let before = state
            .run_meta_command("beaudy:theme")
            .ok_or("expected meta")?;
        assert!(before.contains("Base font size"));

        let applied = state
            .run_meta_command("beaudy:theme 21")
            .ok_or("expected meta")?;
        assert!(applied.contains("21"));
        assert_eq!(state.typography().prompt_font_size, 21.0);
        Ok(())
    }

    #[test]
    fn version_reports_the_packaged_release() -> Result<(), Box<dyn std::error::Error>> {
        let mut state = state_with_prompt("")?;
        let response = state
            .run_meta_command("beaudy:version")
            .ok_or("expected meta")?;
        assert!(response.contains(env!("CARGO_PKG_VERSION")));
        Ok(())
    }

    #[test]
    fn completes_a_partial_builtin_name() {
        let partial = "beaudy:s";
        assert_eq!(
            ghost_suffix(partial, partial.len()).as_deref(),
            Some("ession")
        );
        // Matching is case-insensitive, exactly like `run_meta_command`.
        let shouting = "beaudy:HE";
        assert_eq!(
            ghost_suffix(shouting, shouting.len()).as_deref(),
            Some("lp")
        );
    }

    #[test]
    fn completes_help_topics_once_the_argument_slot_opens() {
        let partial = "beaudy:help t";
        assert_eq!(
            ghost_suffix(partial, partial.len()).as_deref(),
            Some("heme")
        );
        let topic = "beaudy:help se";
        assert_eq!(ghost_suffix(topic, topic.len()).as_deref(), Some("ssion"));
    }

    // EDGE CASES
    #[test]
    fn offers_no_ghost_for_ambiguous_or_unrelated_lines() {
        // Every built-in starts with a different letter, so a bare prefix shares
        // nothing to complete and a non-meta line is never touched.
        let bare = "beaudy:";
        assert_eq!(ghost_suffix(bare, bare.len()), None);
        let unknown = "beaudy:frobnicate";
        assert_eq!(ghost_suffix(unknown, unknown.len()), None);
        let shell = "ls -la";
        assert_eq!(ghost_suffix(shell, shell.len()), None);
    }

    #[test]
    fn stops_completing_once_the_line_leaves_the_completion_slot() {
        // An already-exact name gains no trailing junk.
        let complete = "beaudy:session";
        assert_eq!(ghost_suffix(complete, complete.len()), None);
        // `theme` takes a number and `help` only ever takes one topic.
        let sized = "beaudy:theme 21";
        assert_eq!(ghost_suffix(sized, sized.len()), None);
        let extra = "beaudy:help theme extra";
        assert_eq!(ghost_suffix(extra, extra.len()), None);
        // The caret must sit at the end, because the ghost only appends there.
        let mid_line = "beaudy:s";
        assert_eq!(ghost_suffix(mid_line, 3), None);
    }

    #[test]
    fn ordinary_input_is_never_intercepted() -> Result<(), Box<dyn std::error::Error>> {
        let mut state = state_with_prompt("")?;
        assert!(state.run_meta_command("ls -la").is_none());
        assert!(state.run_meta_command("wsl: beaudy:help").is_none());
        // The prefix is matched case-insensitively, so `BEAUDY:HELP` still lands here.
        assert!(state.run_meta_command("BEAUDY:help").is_some());
        Ok(())
    }

    #[test]
    fn a_bare_prefix_defaults_to_help() -> Result<(), Box<dyn std::error::Error>> {
        let mut state = state_with_prompt("")?;
        let response = state.run_meta_command(META_PREFIX).ok_or("expected meta")?;
        assert!(response.contains("Built-in commands"));
        Ok(())
    }

    // ERRORS
    #[test]
    fn unknown_commands_answer_instead_of_reaching_a_shell()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut state = state_with_prompt("")?;
        let response = state
            .run_meta_command("beaudy:frobnicate")
            .ok_or("expected meta")?;
        assert!(response.contains("unknown command `frobnicate`"));
        Ok(())
    }

    #[test]
    fn a_non_numeric_theme_size_is_rejected_without_mutating_state()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut state = state_with_prompt("")?;
        let before = state.typography().prompt_font_size;
        let response = state
            .run_meta_command("beaudy:theme huge")
            .ok_or("expected meta")?;
        assert!(response.contains("expects a number"));
        assert_eq!(state.typography().prompt_font_size, before);
        Ok(())
    }
}
