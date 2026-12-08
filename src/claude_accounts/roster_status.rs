#[derive(Clone, Debug, Default, PartialEq)]
pub(in super::super) struct Account {
    pub(in super::super) signed_in: bool,
    pub(in super::super) email: Option<String>,
    pub(super) org: Option<String>,
    pub(in super::super) plan: Option<String>,
    pub(in super::super) auth_method: Option<String>,
    pub(in super::super) api_provider: Option<String>,
    pub(in super::super) config_directory: Option<String>,
    pub(in super::super) expires: Option<jiff::Timestamp>,
}

pub(in super::super) fn parse(bytes: &[u8]) -> Option<Account> {
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let field = |name: &str| {
        value
            .get(name)
            .and_then(|field| field.as_str())
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let plan = field("subscriptionType").map(|subscription| {
        field("planTier")
            .filter(|tier| {
                tier.strip_prefix(&subscription)
                    .is_some_and(|rest| rest.starts_with('_'))
            })
            .unwrap_or(subscription)
    });
    Some(Account {
        signed_in: value.get("loggedIn")?.as_bool()?,
        email: field("email"),
        org: field("orgId"),
        plan,
        auth_method: value
            .get("authMethod")
            .and_then(|v| v.as_str())
            .map(str::to_owned),
        api_provider: value
            .get("apiProvider")
            .and_then(|v| v.as_str())
            .map(str::to_owned),
        config_directory: value
            .get("configDirectory")
            .and_then(|v| v.as_str())
            .map(str::to_owned),
        expires: value
            .get("loginExpiresAt")
            .and_then(|field| field.as_str())
            .and_then(|text| text.parse().ok()),
    })
}
