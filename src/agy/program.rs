use super::children::Children;
use crate::process_group::Group;
use std::{ffi::OsString, io::ErrorKind, process::Command, sync::Arc};

pub(super) const NOT_FOUND: &str = "agy executable not found in PATH";

#[derive(Clone)]
pub(crate) enum Program {
    Search(OsString),
    #[cfg(test)]
    Fixed(std::path::PathBuf),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum StartError {
    NotFound,
    Failed,
}

impl Program {
    pub(super) fn start(
        &self,
        children: &Arc<Children>,
        prepare: impl FnOnce(&mut Command),
    ) -> Result<Group, StartError> {
        let path = match self {
            Self::Search(search) => {
                super::local::find_program(search).ok_or(StartError::NotFound)?
            }
            #[cfg(test)]
            Self::Fixed(path) => path.clone(),
        };
        let mut command = Command::new(&path);
        prepare(&mut command);
        children.spawn(&mut command).map_err(|error| {
            if error.kind() == ErrorKind::NotFound && !path.is_file() {
                StartError::NotFound
            } else {
                StartError::Failed
            }
        })
    }
}
