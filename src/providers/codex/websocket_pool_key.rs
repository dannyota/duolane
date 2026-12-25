use crate::codex_accounts::HomeIdentity;
use crate::providers::codex::continuation::ContinuationReservation;
use crate::providers::codex::translate::reasoning_signature::ReasoningAccount;
use crate::request_identity::ConversationIdentity;

#[derive(Clone, PartialEq, Eq, Hash)]
pub(in crate::providers::codex) struct PoolKey {
    pub(super) owner: ConversationIdentity,
    pub(super) account: ReasoningAccount,
    pub(super) home: Option<HomeIdentity>,
    pub(super) continues: bool,
}

#[cfg(test)]
impl PoolKey {
    pub(super) fn for_tests(owner: ConversationIdentity, continues: bool) -> Self {
        Self {
            owner,
            account: ReasoningAccount::default(),
            home: None,
            continues,
        }
    }
}

pub(in crate::providers::codex) fn reservation_pool_owner(
    reservation: Option<&ContinuationReservation>,
) -> Option<PoolKey> {
    let reservation = reservation?;
    Some(PoolKey {
        owner: reservation.owner()?.clone(),
        account: reservation.account().clone(),
        home: reservation.home().cloned(),
        continues: reservation.candidate().disabled_reason.as_deref() != Some("disabled"),
    })
}
