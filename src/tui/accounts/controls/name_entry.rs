use crossterm::event::KeyCode;

const NAME_CHARS: usize = 32;

pub(in crate::tui::accounts) enum Typed {
    Edited,
    Cancelled,
    Entered(String),
    Ignored,
}

pub(in crate::tui::accounts) fn type_name(input: &mut String, code: KeyCode) -> Typed {
    match code {
        KeyCode::Char(c)
            if (c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
                && input.len() < NAME_CHARS =>
        {
            input.push(c);
            Typed::Edited
        }
        KeyCode::Backspace => {
            input.pop();
            Typed::Edited
        }
        KeyCode::Esc => Typed::Cancelled,
        KeyCode::Enter => Typed::Entered(input.clone()),
        _ => Typed::Ignored,
    }
}

pub(in crate::tui::accounts) fn name_refusal(name: &str, listed: bool) -> Option<String> {
    if !crate::account_store::valid_name(name) {
        Some("Use 1 to 32 of a-z, 0-9, - or _, starting with a letter or digit".into())
    } else if listed {
        Some(format!("{name} already exists; press l on it"))
    } else {
        None
    }
}
