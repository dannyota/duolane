use std::ffi::OsString;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Arity {
    None,
    Required,
    Optional,
    Variadic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FlagKind {
    Normal,
    Print,
    Worktree,
    KeepFlag,
    KeepValue,
    KeepVariadic,
    AllowEqNone,
}

struct OptionSpec {
    arity: Arity,
    kind: FlagKind,
}

const SUBCOMMANDS: [&str; 22] = [
    "agents",
    "attach",
    "auth",
    "auto-mode",
    "doctor",
    "gateway",
    "import",
    "install",
    "logs",
    "mcp",
    "plugin",
    "plugins",
    "purge",
    "remote-control",
    "respawn",
    "rm",
    "setup-token",
    "stop",
    "kill",
    "ultrareview",
    "update",
    "upgrade",
];

fn long_option(name: &[u8]) -> Option<OptionSpec> {
    let (arity, kind) = match name {
        b"--print" => (Arity::None, FlagKind::Print),
        b"--worktree" => (Arity::Optional, FlagKind::Worktree),
        b"--dangerously-skip-permissions" => (Arity::None, FlagKind::KeepFlag),
        b"--model" | b"--permission-mode" => (Arity::Required, FlagKind::KeepValue),
        b"--add-dir" => (Arity::Variadic, FlagKind::KeepVariadic),
        b"--tmux" => (Arity::None, FlagKind::AllowEqNone),
        b"--allow-dangerously-skip-permissions"
        | b"--ax-screen-reader"
        | b"--bg"
        | b"--background"
        | b"--bare"
        | b"--brief"
        | b"--chrome"
        | b"--no-chrome"
        | b"--continue"
        | b"--desktop"
        | b"--disable-auto-mode"
        | b"--disable-slash-commands"
        | b"--enable-auth-status"
        | b"--exclude-dynamic-system-prompt-sections"
        | b"--fork-session"
        | b"--forward-subagent-text"
        | b"--help"
        | b"--ide"
        | b"--include-hook-events"
        | b"--include-partial-messages"
        | b"--init"
        | b"--init-only"
        | b"--maintenance"
        | b"--no-session-persistence"
        | b"--replay-user-messages"
        | b"--restricted"
        | b"--safe-mode"
        | b"--strict-mcp-config"
        | b"--verbose"
        | b"--version" => (Arity::None, FlagKind::Normal),
        b"--agent"
        | b"--agents"
        | b"--append-system-prompt"
        | b"--append-system-prompt-file"
        | b"--autocompact"
        | b"--debug-file"
        | b"--effort"
        | b"--environment"
        | b"--fallback-model"
        | b"--input-format"
        | b"--json-schema"
        | b"--max-budget-usd"
        | b"--max-turns"
        | b"--name"
        | b"--output-format"
        | b"--permission-prompt-tool"
        | b"--permission-prompts"
        | b"--plugin-dir"
        | b"--plugin-url"
        | b"--remote-control-session-name-prefix"
        | b"--session-id"
        | b"--setting-sources"
        | b"--settings"
        | b"--system-prompt"
        | b"--system-prompt-file"
        | b"--system-prompt-snapshot"
        | b"--teammate-mode" => (Arity::Required, FlagKind::Normal),
        b"--cloud"
        | b"--debug"
        | b"--from-pr"
        | b"--prompt-suggestions"
        | b"--remote-control"
        | b"--resume"
        | b"--teleport" => (Arity::Optional, FlagKind::Normal),
        b"--allowedTools"
        | b"--allowed-tools"
        | b"--betas"
        | b"--channels"
        | b"--dangerously-load-development-channels"
        | b"--disallowedTools"
        | b"--disallowed-tools"
        | b"--file"
        | b"--mcp-config"
        | b"--tools" => (Arity::Variadic, FlagKind::Normal),
        _ => return None,
    };
    Some(OptionSpec { arity, kind })
}

fn is_option(argument: &OsString) -> bool {
    let bytes = argument.as_encoded_bytes();
    bytes.starts_with(b"-") && bytes.len() > 1
}

fn display_arg(argument: &OsString) -> String {
    crate::text::filter_terminal_text(&argument.to_string_lossy())
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Classification {
    is_print: bool,
    is_worktree: bool,
    is_subcommand: bool,
    notice: Option<String>,
    resume_flags: Vec<OsString>,
}

impl Classification {
    pub(super) fn switchable(&self) -> bool {
        !self.is_print && !self.is_worktree && !self.is_subcommand && self.notice.is_none()
    }

    pub(super) fn is_print(&self) -> bool {
        self.is_print
    }

    pub(super) fn is_worktree(&self) -> bool {
        self.is_worktree
    }

    pub(super) fn is_subcommand(&self) -> bool {
        self.is_subcommand
    }

    pub(super) fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    pub(super) fn resume_arguments(&self, session: &str) -> Vec<OsString> {
        let mut kept = self.resume_flags.clone();
        kept.push(OsString::from("--resume"));
        kept.push(OsString::from(session));
        kept
    }
}

pub(super) fn classify(arguments: &[OsString]) -> Classification {
    let mut out = Classification::default();
    let mut index = 0;
    let mut seen_positional = false;
    while index < arguments.len() {
        let argument = &arguments[index];
        let bytes = argument.as_encoded_bytes();
        if bytes == b"--" {
            break;
        }
        if bytes.starts_with(b"--") {
            let (flag, has_eq) = match bytes.iter().position(|b| *b == b'=') {
                Some(pos) => (&bytes[..pos], true),
                None => (bytes, false),
            };
            let Some(spec) = long_option(flag) else {
                if out.notice.is_none() {
                    out.notice = Some(format!("unrecognized option {}", display_arg(argument)));
                }
                index += 1;
                continue;
            };
            if has_eq {
                match spec.kind {
                    FlagKind::Print => out.is_print = true,
                    FlagKind::Worktree => out.is_worktree = true,
                    FlagKind::KeepValue | FlagKind::KeepVariadic => {
                        out.resume_flags.push(argument.clone());
                    }
                    FlagKind::KeepFlag => {
                        if out.notice.is_none() {
                            out.notice = Some(format!(
                                "unexpected value for option {}",
                                display_arg(argument)
                            ));
                        }
                    }
                    FlagKind::AllowEqNone => {}
                    FlagKind::Normal => {
                        if spec.arity == Arity::None && out.notice.is_none() {
                            out.notice = Some(format!(
                                "unexpected value for option {}",
                                display_arg(argument)
                            ));
                        }
                    }
                }
                index += 1;
                continue;
            }
            match spec.arity {
                Arity::None => {
                    match spec.kind {
                        FlagKind::Print => out.is_print = true,
                        FlagKind::KeepFlag => out.resume_flags.push(argument.clone()),
                        _ => {}
                    }
                    index += 1;
                }
                Arity::Required => {
                    if let Some(value) = arguments.get(index + 1)
                        && value.as_encoded_bytes() != b"--"
                    {
                        if spec.kind == FlagKind::KeepValue {
                            out.resume_flags.push(argument.clone());
                            out.resume_flags.push(value.clone());
                        }
                        index += 2;
                    } else {
                        if out.notice.is_none() {
                            out.notice = Some(format!(
                                "missing value for option {}",
                                display_arg(argument)
                            ));
                        }
                        index += 1;
                    }
                }
                Arity::Optional => {
                    if spec.kind == FlagKind::Worktree {
                        out.is_worktree = true;
                    }
                    if let Some(value) = arguments.get(index + 1)
                        && value.as_encoded_bytes() != b"--"
                        && !is_option(value)
                    {
                        index += 2;
                    } else {
                        index += 1;
                    }
                }
                Arity::Variadic => {
                    let start = index + 1;
                    let mut end = start;
                    while let Some(value) = arguments.get(end)
                        && value.as_encoded_bytes() != b"--"
                        && !is_option(value)
                    {
                        end += 1;
                    }
                    if end == start {
                        if out.notice.is_none() {
                            out.notice = Some(format!(
                                "missing value for option {}",
                                display_arg(argument)
                            ));
                        }
                        index += 1;
                    } else {
                        if spec.kind == FlagKind::KeepVariadic {
                            out.resume_flags.push(argument.clone());
                            out.resume_flags.extend_from_slice(&arguments[start..end]);
                        }
                        index = end;
                    }
                }
            }
            continue;
        }
        if bytes.starts_with(b"-") && bytes.len() > 1 {
            let rest = &bytes[1..];
            let mut pos = 0;
            let mut advance = 1;
            while pos < rest.len() {
                match rest[pos] {
                    b'p' => {
                        out.is_print = true;
                        pos += 1;
                    }
                    b'c' | b'h' | b'v' => {
                        pos += 1;
                    }
                    b'w' => {
                        out.is_worktree = true;
                        if pos + 1 < rest.len() {
                            break;
                        }
                        if let Some(value) = arguments.get(index + 1)
                            && value.as_encoded_bytes() != b"--"
                            && !is_option(value)
                        {
                            advance = 2;
                        }
                        break;
                    }
                    b'd' | b'r' => {
                        if pos + 1 < rest.len() {
                            break;
                        }
                        if let Some(value) = arguments.get(index + 1)
                            && value.as_encoded_bytes() != b"--"
                            && !is_option(value)
                        {
                            advance = 2;
                        }
                        break;
                    }
                    b'n' => {
                        if pos + 1 < rest.len() {
                            break;
                        }
                        if let Some(value) = arguments.get(index + 1)
                            && value.as_encoded_bytes() != b"--"
                        {
                            advance = 2;
                        } else if out.notice.is_none() {
                            out.notice = Some(format!(
                                "missing value for option {}",
                                display_arg(argument)
                            ));
                        }
                        break;
                    }
                    _ => {
                        if out.notice.is_none() {
                            out.notice =
                                Some(format!("unrecognized option {}", display_arg(argument)));
                        }
                        break;
                    }
                }
            }
            index += advance;
            continue;
        }
        if !seen_positional && out.notice.is_none() {
            seen_positional = true;
            if SUBCOMMANDS
                .iter()
                .any(|command| bytes == command.as_bytes())
            {
                out.is_subcommand = true;
                break;
            }
        } else {
            seen_positional = true;
        }
        index += 1;
    }
    out
}

pub(super) fn settings_arguments(arguments: &[OsString]) -> Vec<OsString> {
    let mut values = Vec::new();
    let mut index = 0;
    while index < arguments.len() {
        let argument = &arguments[index];
        let bytes = argument.as_encoded_bytes();
        if bytes == b"--" {
            break;
        }
        if bytes.starts_with(b"--") {
            let (flag, eq_pos) = match bytes.iter().position(|b| *b == b'=') {
                Some(pos) => (&bytes[..pos], Some(pos)),
                None => (bytes, None),
            };
            if flag == b"--settings" {
                if let Some(pos) = eq_pos {
                    let raw = &bytes[pos + 1..];
                    values.push(unsafe { OsString::from_encoded_bytes_unchecked(raw.to_vec()) });
                    index += 1;
                } else if let Some(val) = arguments.get(index + 1)
                    && val.as_encoded_bytes() != b"--"
                {
                    values.push(val.clone());
                    index += 2;
                } else {
                    index += 1;
                }
                continue;
            }
            let Some(spec) = long_option(flag) else {
                index += 1;
                continue;
            };
            if eq_pos.is_some() {
                index += 1;
                continue;
            }
            match spec.arity {
                Arity::None => index += 1,
                Arity::Required => {
                    if arguments
                        .get(index + 1)
                        .is_some_and(|v| v.as_encoded_bytes() != b"--")
                    {
                        index += 2;
                    } else {
                        index += 1;
                    }
                }
                Arity::Optional => {
                    if arguments
                        .get(index + 1)
                        .is_some_and(|v| v.as_encoded_bytes() != b"--" && !is_option(v))
                    {
                        index += 2;
                    } else {
                        index += 1;
                    }
                }
                Arity::Variadic => {
                    let start = index + 1;
                    let mut end = start;
                    while let Some(v) = arguments.get(end)
                        && v.as_encoded_bytes() != b"--"
                        && !is_option(v)
                    {
                        end += 1;
                    }
                    index = if end == start { index + 1 } else { end };
                }
            }
            continue;
        }
        if bytes.starts_with(b"-") && bytes.len() > 1 {
            let rest = &bytes[1..];
            let mut pos = 0;
            let mut advance = 1;
            while pos < rest.len() {
                match rest[pos] {
                    b'p' | b'c' | b'h' | b'v' => pos += 1,
                    b'w' | b'd' | b'r' => {
                        if pos + 1 == rest.len()
                            && arguments
                                .get(index + 1)
                                .is_some_and(|v| v.as_encoded_bytes() != b"--" && !is_option(v))
                        {
                            advance = 2;
                        }
                        break;
                    }
                    b'n' => {
                        if pos + 1 == rest.len()
                            && arguments
                                .get(index + 1)
                                .is_some_and(|v| v.as_encoded_bytes() != b"--")
                        {
                            advance = 2;
                        }
                        break;
                    }
                    _ => break,
                }
            }
            index += advance;
            continue;
        }
        index += 1;
    }
    values
}

pub(super) fn should_report_notice(
    interactive_stdio: bool,
    explicit_config_dir: bool,
    classified: &Classification,
) -> Option<&str> {
    if interactive_stdio
        && !classified.is_print()
        && !explicit_config_dir
        && !classified.is_subcommand()
        && !classified.is_worktree()
    {
        classified.notice()
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::{classify, should_report_notice};

    fn words(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn subcommands_disable_switching_while_prompts_and_after_double_dash_stay_switchable() {
        for subcommand in [
            "agents",
            "attach",
            "auth",
            "auto-mode",
            "doctor",
            "gateway",
            "import",
            "install",
            "logs",
            "mcp",
            "plugin",
            "plugins",
            "purge",
            "remote-control",
            "respawn",
            "rm",
            "setup-token",
            "stop",
            "kill",
            "ultrareview",
            "update",
            "upgrade",
        ] {
            let result = classify(&words(&[subcommand, "--unknown-sub-flag"]));
            assert!(!result.switchable(), "{subcommand}");
            assert!(result.is_subcommand(), "{subcommand}");
            assert!(result.notice().is_none(), "{subcommand}");
        }
        let prompt = classify(&words(&["fix the bug", "doctor"]));
        assert!(prompt.switchable());
        let after_separator = classify(&words(&["--", "doctor"]));
        assert!(after_separator.switchable());
    }

    #[test]
    fn option_values_and_double_dash_are_not_mistaken_for_flags_or_commands() {
        for case in [
            &["--model", "-p"][..],
            &["--model", "doctor"],
            &["--model=auth"],
            &["-r", "auth"],
            &["-n", "-w"],
            &["-nplan"],
            &["--add-dir", "/tmp/a", "doctor"],
            &["--permission-mode", "plan"],
            &["please pass -p"],
            &["--", "-p", "-w", "auth", "--unknown"],
        ] {
            let result = classify(&words(case));
            assert!(result.switchable(), "{case:?}");
        }
        let after_opt = classify(&words(&["--model", "opus", "auth"]));
        assert!(!after_opt.switchable());
        assert!(after_opt.is_subcommand());
    }

    #[test]
    fn print_and_worktree_forms_disable_switching() {
        for case in [
            &["-p"][..],
            &["--print"],
            &["--print=true"],
            &["-cp"],
            &["-pc"],
            &["-phello"],
            &["--debug", "-p"],
        ] {
            let result = classify(&words(case));
            assert!(!result.switchable(), "{case:?}");
            assert!(result.is_print(), "{case:?}");
        }
        for case in [
            &["-w"][..],
            &["-wfeat"],
            &["-w", "feat"],
            &["-wproject"],
            &["-cw"],
            &["--worktree"],
            &["--worktree=feat"],
        ] {
            let result = classify(&words(case));
            assert!(!result.switchable(), "{case:?}");
            assert!(result.is_worktree(), "{case:?}");
            assert!(!result.is_print(), "{case:?}");
        }
    }

    #[test]
    fn classifier_notice_is_suppressed_for_non_terminal_and_print_launches() {
        let unknown = classify(&words(&["--future-flag"]));
        assert!(!unknown.switchable());
        assert!(should_report_notice(true, false, &unknown).is_some());
        assert!(should_report_notice(false, false, &unknown).is_none());

        let print_and_unknown = classify(&words(&["-p", "--future-flag"]));
        assert!(!print_and_unknown.switchable());
        assert!(should_report_notice(true, false, &print_and_unknown).is_none());

        let unknown_then_print = classify(&words(&["--future-flag", "--print"]));
        assert!(!unknown_then_print.switchable());
        assert!(should_report_notice(true, false, &unknown_then_print).is_none());

        let missing_value = classify(&words(&["--model"]));
        assert!(!missing_value.switchable());
        assert!(should_report_notice(true, false, &missing_value).is_some());

        let empty_variadic = classify(&words(&["--add-dir", "--model", "opus"]));
        assert!(!empty_variadic.switchable());
        assert!(should_report_notice(true, false, &empty_variadic).is_some());
    }

    #[test]
    fn resume_arguments_keep_complete_variadic_add_dir_and_allowed_flags() {
        let parsed = classify(&words(&[
            "--model",
            "opus",
            "--continue",
            "--permission-mode=plan",
            "--add-dir",
            "/tmp/one",
            "/tmp/two",
            "--add-dir=/tmp/three",
            "--dangerously-skip-permissions",
            "--add-dir",
            "/tmp/four",
            "--",
            "--model",
            "ignored",
            "--add-dir",
            "/tmp/ignored",
        ]));
        assert!(parsed.switchable());
        assert_eq!(
            parsed.resume_arguments("550e8400-e29b-41d4-a716-446655440000"),
            words(&[
                "--model",
                "opus",
                "--permission-mode=plan",
                "--add-dir",
                "/tmp/one",
                "/tmp/two",
                "--add-dir=/tmp/three",
                "--dangerously-skip-permissions",
                "--add-dir",
                "/tmp/four",
                "--resume",
                "550e8400-e29b-41d4-a716-446655440000",
            ])
        );
    }
}
