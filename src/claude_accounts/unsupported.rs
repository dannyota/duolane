pub fn switch_here(_: Option<String>, _: bool) -> anyhow::Result<()> {
    anyhow::bail!("Claude accounts are unavailable on this platform")
}

pub fn switch(
    _: Option<String>,
    _: bool,
    _: Vec<std::ffi::OsString>,
    _: Option<String>,
) -> anyhow::Result<()> {
    anyhow::bail!("Claude accounts are unavailable on this platform")
}

pub(crate) struct Profile;
impl Profile {
    pub(crate) fn path(&self) -> &std::path::Path {
        unreachable!()
    }
    pub(crate) fn name(&self) -> Option<&str> {
        unreachable!()
    }
    pub(crate) fn settings(&self) -> anyhow::Result<Option<Vec<u8>>> {
        unreachable!()
    }
    pub(crate) fn recheck(&self) -> anyhow::Result<()> {
        unreachable!()
    }
}
pub(crate) fn prepare_launch(
    _: Option<(&str, Option<&str>)>,
    _: u16,
) -> anyhow::Result<(
    Option<Profile>,
    Option<std::fs::File>,
    super::LaunchEnvironment,
)> {
    Ok((None, None, super::LaunchEnvironment::default()))
}

pub fn login(_: Option<String>, _: Option<super::Confirmed>, _: bool) -> anyhow::Result<String> {
    anyhow::bail!("Claude accounts are unavailable on this platform")
}
pub fn announce(_: &str) -> anyhow::Result<()> {
    anyhow::bail!("Claude accounts are unavailable on this platform")
}
pub fn list() -> anyhow::Result<()> {
    anyhow::bail!("Claude accounts are unavailable on this platform")
}
pub fn remove(_: String, _: bool, _: Option<super::Confirmed>) -> anyhow::Result<()> {
    anyhow::bail!("Claude accounts are unavailable on this platform")
}
pub fn select(_: Option<String>) -> anyhow::Result<()> {
    anyhow::bail!("Claude accounts are unavailable on this platform")
}
pub fn quota_hook() -> anyhow::Result<()> {
    Ok(())
}
