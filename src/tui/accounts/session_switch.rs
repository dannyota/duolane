use std::time::{Duration, Instant};

use super::Accounts;

const ANSWER_WAIT: Duration = Duration::from_secs(10);

pub(super) struct InPlace {
    pub(super) launch: String,
    pub(super) label: String,
}

pub(super) struct Awaiting {
    launch: String,
    label: String,
    target: String,
    deadline: Instant,
}

pub(super) fn label(project: Option<&str>, session: &str) -> String {
    let name = project
        .and_then(|project| project.rsplit('/').find(|part| !part.is_empty()))
        .map(crate::text::terminal_text)
        .filter(|name| !name.is_empty());
    name.unwrap_or_else(|| session.chars().take(8).collect())
}

impl Accounts {
    pub(in crate::tui) fn switch_session(&mut self, session: Option<&str>, project: Option<&str>) {
        if !self.local || self.controls.active() {
            return;
        }
        self.cancel();
        let Some(session) = session else {
            self.status = "Select a Claude Code session to switch".into();
            return;
        };
        let Some(launch) = crate::intercept::launch_for_session(session) else {
            self.status =
                "This session was not started by duolane claude, so it cannot switch in place"
                    .into();
            return;
        };
        let label = label(project, session);
        if self.overridden {
            return;
        }
        self.in_place = Some(InPlace { launch, label });
        self.next_in_place();
        if self.pending.is_none() {
            self.in_place = None;
        }
    }

    pub(in crate::tui) fn next_in_place(&mut self) {
        let after = self.pending.as_ref().map(|(name, _)| name.clone());
        let states = self.current_states();
        let index = super::quick::target(&self.names, &states, &self.selected, after.as_deref())
            .or_else(|| {
                after
                    .as_ref()
                    .and_then(|name| self.names.iter().position(|item| item == name))
            });
        if let Some(index) = index {
            self.confirmation_visible = false;
            self.pending = Some((self.names[index].clone(), self.selected.clone()));
            self.status.clear();
        } else {
            self.status = "No other profile to switch to".into();
        }
    }

    pub(in crate::tui) fn switching_in_place(&self) -> bool {
        self.in_place.is_some()
    }

    pub(super) fn send_in_place(&mut self, target: &str, in_place: InPlace) {
        match crate::intercept::send_switch(&in_place.launch, target) {
            Ok(()) => {
                self.status = format!("Switching {} to {target}…", in_place.label);
                self.awaiting = Some(Awaiting {
                    launch: in_place.launch,
                    label: in_place.label,
                    target: target.to_owned(),
                    deadline: Instant::now() + ANSWER_WAIT,
                });
            }
            Err(error) => self.status = format!("Switch not sent: {error:#}"),
        }
    }

    pub(super) fn poll_in_place(&mut self) {
        let Some(awaiting) = &self.awaiting else {
            return;
        };
        let status = match crate::intercept::switch_answer(&awaiting.launch) {
            Ok(Some(Ok(_))) => format!(
                "{} resumes under {} in its terminal",
                awaiting.label, awaiting.target
            ),
            Ok(Some(Err(error))) => format!(
                "{} did not switch: {}",
                awaiting.label,
                crate::text::terminal_text(&error)
            ),
            Ok(None) if Instant::now() < awaiting.deadline => return,
            Ok(None) => format!("{} did not answer the switch", awaiting.label),
            Err(error) => format!("{} did not switch: {error:#}", awaiting.label),
        };
        self.status = status;
        self.awaiting = None;
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::label;
    use crate::tui::accounts::Accounts;
    use std::os::unix::fs::PermissionsExt;

    const LAUNCH: &str = "0123456789abcdef0123456789abcdef";

    fn launch_dir() -> std::path::PathBuf {
        let root = crate::paths::state_dir().join("launches");
        let dir = root.join(LAUNCH);
        std::fs::create_dir_all(&dir).unwrap();
        for path in [&crate::paths::state_dir(), &root, &dir] {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let session = dir.join("session");
        std::fs::write(&session, "sess-1").unwrap();
        std::fs::set_permissions(&session, std::fs::Permissions::from_mode(0o600)).unwrap();
        dir
    }

    fn accounts() -> Accounts {
        let mut accounts = Accounts::new(true);
        accounts.names = vec!["default".into(), "backup".into(), "work".into()];
        accounts.selected = "work".into();
        accounts
    }

    #[test]
    fn switching_a_session_sends_the_confirmed_profile_to_its_launch() {
        let dir = launch_dir();
        let mut accounts = accounts();
        accounts.switch_session(Some("sess-1"), Some("/home/toy/shop"));
        assert_eq!(
            accounts.pending.as_ref().map(|(name, _)| name.as_str()),
            Some("default")
        );
        let text = crate::tui::tests::buffer_text(&crate::tui::tests::draw(80, 24, |frame| {
            accounts.render_confirmation(frame, frame.area())
        }));
        assert!(text.contains("Switch session") && text.contains("Resume shop under"));
        assert!(text.contains("Enter switch"));
        accounts.confirm();
        assert_eq!(
            std::fs::read_to_string(dir.join("request")).unwrap(),
            "default"
        );
        assert_eq!(accounts.selected, "work");
        assert_eq!(accounts.status, "Switching shop to default…");
        let result = dir.join("result");
        std::fs::write(&result, "ok Switching").unwrap();
        std::fs::set_permissions(&result, std::fs::Permissions::from_mode(0o600)).unwrap();
        accounts.poll_in_place();
        assert_eq!(
            accounts.status,
            "shop resumes under default in its terminal"
        );
    }

    #[test]
    fn a_session_without_a_live_launch_cannot_switch_in_place() {
        launch_dir();
        let mut accounts = accounts();
        accounts.switch_session(Some("sess-other"), None);
        assert!(!accounts.confirming());
        assert!(accounts.status.contains("not started by duolane claude"));
        accounts.switch_session(None, None);
        assert!(!accounts.confirming());
        let mut read_only = Accounts::new(false);
        read_only.switch_session(Some("sess-1"), None);
        assert!(!read_only.confirming() && read_only.status.is_empty());
    }

    #[test]
    fn session_label_names_the_project_folder_or_the_session() {
        assert_eq!(label(Some("/home/toy/duolane/"), "abc"), "duolane");
        assert_eq!(label(Some("toy\u{1b}[2J"), "abc"), "toy[2J");
        assert_eq!(label(None, "0b9c2f7e-1d3a"), "0b9c2f7e");
    }
}
