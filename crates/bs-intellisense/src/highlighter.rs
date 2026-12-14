//! @file `highlighter.rs`
//!
//! @version 0.2.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary `Tree-sitter` Bash/`PowerShell` AST syntax analyzer, safety guardrails, and pills.
//!
//! @since 13/12/2026
//! @updated 14/12/2026

// ---------- IMPORTS
use std::ops::Range;
use std::path::Path;

use bs_core::{BackendTarget, translate_command_paths};
use tree_sitter::{Node, Parser};

use crate::error::IntellisenseError;

// ---------- CONSTANTS
/// Built-in commands highlighted as [`TokenKind::Builtin`].
const SHELL_BUILTINS: &[&str] = &[
    "alias",
    "cd",
    "clear",
    "cls",
    "echo",
    "exit",
    "export",
    "Get-ChildItem",
    "Get-Content",
    "Get-Location",
    "printf",
    "Set-Location",
    "source",
    "unalias",
    "Write-Host",
];

/// POSIX commands that trigger `[Route to WSL2 (Ctrl+Enter)]` inside Windows shells.
const LINUX_ONLY_COMMANDS: &[&str] = &[
    "apt",
    "apt-get",
    "awk",
    "chmod",
    "chown",
    "df",
    "du",
    "grep",
    "head",
    "ln",
    "ls",
    "sed",
    "systemctl",
    "tail",
    "tar",
    "touch",
    "uname",
    "which",
];

/// Windows-native commands that suggest routing back to `pwsh` when inside `WSL`.
const WINDOWS_ONLY_COMMANDS: &[&str] = &[
    "diskpart",
    "Get-ChildItem",
    "Get-Process",
    "ipconfig",
    "powershell",
    "pwsh",
    "winget",
];

/// High-risk flags underlined in `--bs-crimson` by the Destructive Guardrail Pulse.
const DESTRUCTIVE_FLAGS: &[&str] = &["-rf", "-fr", "--force", "--hard", "--no-preserve-root"];

// ---------- TYPES
/// Semantic token category mapped to `BeaudyShell` palette colors.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum TokenKind {
    /// Executable command name.
    Command,
    /// Shell built-in keyword.
    Builtin,
    /// Command-line flag (`-x`, `--all`).
    Flag,
    /// Quoted string literal.
    StringLiteral,
    /// Environment or shell variable (`$VAR`).
    Variable,
    /// Pipe operator (`|`).
    Pipe,
    /// Redirection or boolean operator.
    Operator,
    /// Filesystem path argument.
    Path,
    /// Inline comment.
    Comment,
    /// Destructive command or dangerous flag.
    Danger,
    /// Fallback plain text.
    Plain,
}

/// Non-blocking inline diagnostic attached to a [`SyntaxSpan`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum TokenWarning {
    /// Token is valid.
    None,
    /// Path-like argument does not exist on disk (`--bs-amber`).
    MissingPath,
    /// Destructive command/flag pattern (`--bs-crimson`).
    Destructive,
}

/// Highlighted byte range inside the live prompt string.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SyntaxSpan {
    /// Byte slice range inside the prompt input.
    pub range: Range<usize>,
    /// Semantic token role.
    pub kind: TokenKind,
    /// Optional inline warning level.
    pub warning: TokenWarning,
}

/// Overall safety risk assessment for the current prompt line.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum RiskLevel {
    /// Standard command.
    Safe,
    /// Missing path or non-fatal warning.
    Caution,
    /// High-risk destructive command (`--bs-crimson` border pulse).
    Destructive,
}

/// Detailed risk output produced by [`CommandAnalyzer::analyze`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RiskAssessment {
    /// Highest risk level detected on the prompt line.
    pub level: RiskLevel,
    /// Byte ranges underlined in `--bs-crimson`.
    pub danger_ranges: Vec<Range<usize>>,
    /// Accessible explanation announced by `AccessKit`.
    pub reason: Option<String>,
}

/// Inline cross-backend routing suggestion (`design.md` section 3.2).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RoutingSuggestion {
    /// Recommended target backend.
    pub target: BackendTarget,
    /// Pill label rendered at the right edge of the prompt.
    pub label: String,
    /// Pre-translated command text with bridged paths.
    pub translated_command: String,
}

/// Flag token currently under the editor caret for Argument Lens lookup.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActiveFlagToken {
    /// Invoked base command (e.g. `"tar"` or `"git"`).
    pub command: String,
    /// Partial flag prefix typed at the caret (e.g. `"-"` or `"--"`).
    pub flag_prefix: String,
    /// Byte range of the flag token.
    pub byte_range: Range<usize>,
}

/// Borrowed input bundle passed to [`CommandAnalyzer::analyze`].
#[derive(Clone, Copy, Debug)]
pub struct AnalyzeRequest<'a> {
    /// Current prompt buffer text.
    pub input: &'a str,
    /// Active shell backend.
    pub backend: &'a BackendTarget,
    /// Active working directory for path validation.
    pub cwd: &'a Path,
    /// Caret byte offset inside `input`.
    pub cursor_byte: usize,
}

/// Complete live analysis bundle returned on every prompt keystroke.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AnalysisResult {
    /// Non-overlapping sorted syntax spans.
    pub spans: Vec<SyntaxSpan>,
    /// Safety guardrail summary.
    pub risk: RiskAssessment,
    /// Optional cross-backend routing pill.
    pub routing: Option<RoutingSuggestion>,
    /// Optional active flag under the cursor for Argument Lens.
    pub active_flag: Option<ActiveFlagToken>,
}

/// Stateful `Tree-sitter` AST analyzer supporting Bash and `PowerShell` grammars.
pub struct CommandAnalyzer {
    bash_parser: Parser,
    pwsh_parser: Parser,
}

// ---------- METHODS
impl CommandAnalyzer {
    /// Compiles and initializes both `Tree-sitter` Bash and `PowerShell` parsers.
    ///
    /// # Errors
    /// Returns [`IntellisenseError::TreeSitter`] if either grammar fails ABI initialization.
    pub fn new() -> Result<Self, IntellisenseError> {
        let mut bash_parser = Parser::new();
        let bash_lang: tree_sitter::Language = tree_sitter_bash::LANGUAGE.into();
        bash_parser
            .set_language(&bash_lang)
            .map_err(|err| IntellisenseError::TreeSitter {
                reason: err.to_string(),
            })?;

        let mut pwsh_parser = Parser::new();
        let pwsh_lang: tree_sitter::Language = tree_sitter_powershell::LANGUAGE.into();
        pwsh_parser
            .set_language(&pwsh_lang)
            .map_err(|err| IntellisenseError::TreeSitter {
                reason: err.to_string(),
            })?;

        Ok(Self {
            bash_parser,
            pwsh_parser,
        })
    }

    /// Analyzes `input` using the grammar matching `backend`, checking paths against `cwd`.
    pub fn analyze(&mut self, req: &AnalyzeRequest<'_>) -> AnalysisResult {
        let input = req.input;
        let backend = req.backend;
        let cwd = req.cwd;
        let cursor_byte = req.cursor_byte;
        if input.is_empty() {
            return AnalysisResult {
                spans: Vec::new(),
                risk: RiskAssessment {
                    level: RiskLevel::Safe,
                    danger_ranges: Vec::new(),
                    reason: None,
                },
                routing: None,
                active_flag: None,
            };
        }

        let parser = if backend.is_posix() {
            &mut self.bash_parser
        } else {
            &mut self.pwsh_parser
        };

        let mut spans = Vec::new();
        if let Some(tree) = parser.parse(input, None) {
            collect_leaf_spans(tree.root_node(), input, cwd, &mut spans);
        }
        spans.sort_by_key(|s| (s.range.start, s.range.end));

        let risk = evaluate_destructive_risk(input, &mut spans);
        let routing = evaluate_routing_pill(input, backend);
        let active_flag = detect_active_flag(input, cursor_byte);

        AnalysisResult {
            spans,
            risk,
            routing,
            active_flag,
        }
    }
}

// ---------- FUNCTIONS
/// Walks `Tree-sitter` leaves using a cursor and classifies syntax tokens cleanly.
fn collect_leaf_spans(root: Node<'_>, source: &str, cwd: &Path, out: &mut Vec<SyntaxSpan>) {
    let mut cursor = root.walk();
    let mut visited_children = false;

    loop {
        let node = cursor.node();
        if !visited_children && cursor.goto_first_child() {
            visited_children = false;
            continue;
        }

        if node.child_count() == 0 {
            let range = node.start_byte()..node.end_byte();
            if !range.is_empty()
                && let Some(text) = source.get(range.clone())
            {
                let (kind, warning) = classify_leaf_node(node, text, cwd);
                out.push(SyntaxSpan {
                    range,
                    kind,
                    warning,
                });
            }
        }

        if cursor.goto_next_sibling() {
            visited_children = false;
        } else if cursor.goto_parent() {
            visited_children = true;
        } else {
            break;
        }
    }
}

/// Maps a `Tree-sitter` leaf node and parent context to [`TokenKind`] and path warnings.
fn classify_leaf_node(node: Node<'_>, text: &str, cwd: &Path) -> (TokenKind, TokenWarning) {
    let kind_name = node.kind();
    let parent_kind = node.parent().map_or("", |p| p.kind());

    if kind_name.contains("comment") {
        return (TokenKind::Comment, TokenWarning::None);
    }
    if text == "|" {
        return (TokenKind::Pipe, TokenWarning::None);
    }
    if matches!(text, "&&" | "||" | ">" | ">>" | "<" | ";") {
        return (TokenKind::Operator, TokenWarning::None);
    }
    if kind_name.contains("string") || parent_kind.contains("string") {
        return (TokenKind::StringLiteral, TokenWarning::None);
    }
    if kind_name.contains("variable") || text.starts_with('$') {
        return (TokenKind::Variable, TokenWarning::None);
    }
    if parent_kind == "command_name" || kind_name == "command_name" {
        if SHELL_BUILTINS.iter().any(|b| b.eq_ignore_ascii_case(text)) {
            return (TokenKind::Builtin, TokenWarning::None);
        }
        return (TokenKind::Command, TokenWarning::None);
    }
    if text.starts_with('-') && text.len() > 1 {
        return (TokenKind::Flag, TokenWarning::None);
    }
    if looks_like_path_arg(text) {
        let candidate = cwd.join(text);
        let warning = if candidate.exists() || Path::new(text).exists() {
            TokenWarning::None
        } else {
            TokenWarning::MissingPath
        };
        return (TokenKind::Path, warning);
    }

    (TokenKind::Plain, TokenWarning::None)
}

/// Checks for destructive commands (`rm -rf /`, `git reset --hard`, `diskpart`, `Format-Volume`).
fn evaluate_destructive_risk(input: &str, spans: &mut [SyntaxSpan]) -> RiskAssessment {
    let lower = input.to_ascii_lowercase();
    let mut danger_ranges = Vec::new();
    let mut reason: Option<String> = None;

    for flag in DESTRUCTIVE_FLAGS {
        let mut search_from = 0;
        while let Some(rel) = lower.get(search_from..).and_then(|s| s.find(flag)) {
            let start = search_from + rel;
            let end = start + flag.len();
            danger_ranges.push(start..end);
            search_from = end;
        }
    }

    if lower.contains("rm ") && (lower.contains("-rf") || lower.contains(" /")) {
        reason = Some(String::from("Destructive recursive deletion detected"));
    } else if lower.contains("git reset --hard") {
        reason = Some(String::from(
            "git reset --hard discards uncommitted changes",
        ));
    } else if lower.contains("diskpart") || lower.contains("format-volume") {
        if let Some(pos) = lower
            .find("diskpart")
            .or_else(|| lower.find("format-volume"))
        {
            let len = if lower.contains("diskpart") { 8 } else { 13 };
            danger_ranges.push(pos..pos + len);
        }
        reason = Some(String::from(
            "Disk partitioning or formatting command detected",
        ));
    } else if !danger_ranges.is_empty() {
        reason = Some(String::from("Destructive flag detected"));
    }

    for span in spans.iter_mut() {
        let overlaps_danger = danger_ranges
            .iter()
            .any(|d| d.start < span.range.end && span.range.start < d.end);
        if overlaps_danger {
            span.kind = TokenKind::Danger;
            span.warning = TokenWarning::Destructive;
        }
    }

    let has_missing_path = spans.iter().any(|s| s.warning == TokenWarning::MissingPath);
    let level = if !danger_ranges.is_empty() || reason.is_some() {
        RiskLevel::Destructive
    } else if has_missing_path {
        RiskLevel::Caution
    } else {
        RiskLevel::Safe
    };

    RiskAssessment {
        level,
        danger_ranges,
        reason,
    }
}

/// Evaluates whether the leading command belongs natively to the opposite backend.
fn evaluate_routing_pill(input: &str, active: &BackendTarget) -> Option<RoutingSuggestion> {
    let trimmed = input.trim_start();
    if BackendTarget::parse_prefix(trimmed).is_some() {
        return None;
    }
    let first_word = trimmed.split_whitespace().next()?;

    if !active.is_posix() && LINUX_ONLY_COMMANDS.contains(&first_word) {
        let target = BackendTarget::Wsl {
            distro: String::from("Ubuntu"),
        };
        let translated_command = translate_command_paths(trimmed, active, &target);
        return Some(RoutingSuggestion {
            target,
            label: String::from("Route to WSL2 (Ctrl+Enter)"),
            translated_command,
        });
    }

    if active.is_posix() && WINDOWS_ONLY_COMMANDS.contains(&first_word) {
        let target = BackendTarget::Pwsh;
        let translated_command = translate_command_paths(trimmed, active, &target);
        return Some(RoutingSuggestion {
            target,
            label: String::from("Route to PowerShell (Ctrl+Enter)"),
            translated_command,
        });
    }

    None
}

/// Extracts the active command + flag prefix when the caret sits inside a `-...` flag token.
fn detect_active_flag(input: &str, cursor_byte: usize) -> Option<ActiveFlagToken> {
    let clamped = cursor_byte.min(input.len());
    let up_to_cursor = input.get(..clamped)?;
    let command = input.split_whitespace().next()?.to_string();

    let token_start = up_to_cursor
        .rfind(char::is_whitespace)
        .map_or(0, |idx| idx + 1);
    let token = up_to_cursor.get(token_start..)?;
    if !token.starts_with('-') || token_start == 0 {
        return None;
    }

    Some(ActiveFlagToken {
        command,
        flag_prefix: token.to_string(),
        byte_range: token_start..clamped,
    })
}

/// Heuristic detecting relative or rooted path tokens for `--bs-amber` validation.
fn looks_like_path_arg(text: &str) -> bool {
    text.starts_with("./")
        || text.starts_with("../")
        || text.starts_with(".\\")
        || text.starts_with("..\\")
        || text.starts_with('/')
        || (text.len() >= 3
            && text.as_bytes()[1] == b':'
            && text.as_bytes()[0].is_ascii_alphabetic())
}

// ---------- TESTS
#[cfg(test)]
mod tests {
    use super::{AnalyzeRequest, BackendTarget, CommandAnalyzer, Path, RiskLevel};

    // HAPPY PATH
    #[test]
    fn flags_destructive_command_and_suggests_wsl_routing() -> Result<(), Box<dyn std::error::Error>>
    {
        let mut analyzer = CommandAnalyzer::new()?;
        let cwd = Path::new(".");

        let danger = analyzer.analyze(&AnalyzeRequest {
            input: "rm -rf /tmp/test",
            backend: &BackendTarget::Bash,
            cwd,
            cursor_byte: 16,
        });
        assert_eq!(danger.risk.level, RiskLevel::Destructive);
        assert_ne!(danger.risk.danger_ranges.len(), 0, "expected danger ranges");

        let routed = analyzer.analyze(&AnalyzeRequest {
            input: "grep -rn foo ./src",
            backend: &BackendTarget::Pwsh,
            cwd,
            cursor_byte: 18,
        });
        let pill = routed.routing.ok_or("expected WSL routing suggestion")?;
        assert!(pill.label.contains("WSL2"));

        let flag = analyzer.analyze(&AnalyzeRequest {
            input: "tar -x",
            backend: &BackendTarget::Bash,
            cwd,
            cursor_byte: 6,
        });
        let active = flag.active_flag.ok_or("expected active flag token")?;
        assert_eq!(active.command, "tar");
        assert_eq!(active.flag_prefix, "-x");
        Ok(())
    }
}
