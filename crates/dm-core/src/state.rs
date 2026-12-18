use dm_protocol::v1::DownloadState;

use crate::error::CoreError;

/// Events driving legal download lifecycle transitions (`04_CORE_ENGINE_DESIGN.md` §4.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StateTrigger {
    SchedulerAdmit,
    ProbeOk,
    AuthExpired,
    UserPause,
    UserResume,
    RefreshSubmitted,
    AllBytesFlushed,
    IntegrityOk,
    RenameAndCommitOk,
    UserRetry,
    UserCancel,
    FatalError,
}

/// Pure deterministic finite state machine enforcing legal download transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadStateMachine {
    state: DownloadState,
}

impl DownloadStateMachine {
    pub const fn new(initial: DownloadState) -> Self {
        Self { state: initial }
    }

    pub const fn state(&self) -> DownloadState {
        self.state
    }

    /// Returns `true` if `from -> to` is a legal transition edge in the spec.
    pub const fn can_transition(from: DownloadState, to: DownloadState) -> bool {
        use DownloadState::{
            AwaitingRefresh, Cancelled, Completed, Failed, Finalizing, Paused, Probing, Queued,
            Running, Verifying,
        };

        matches!(
            (from, to),
            (Queued, Probing | Paused | Cancelled | Failed)
                | (
                    Probing,
                    Running | AwaitingRefresh | Paused | Failed | Cancelled
                )
                | (
                    Running,
                    Paused | AwaitingRefresh | Verifying | Failed | Cancelled
                )
                | (Paused | Failed, Probing | Cancelled)
                | (AwaitingRefresh, Probing | Paused | Cancelled)
                | (Verifying, Finalizing | Failed)
                | (Finalizing, Completed | Failed)
        )
    }

    /// Transitions directly to `target`, rejecting illegal edges with
    /// [`CoreError::InvalidTransition`].
    pub fn transition_to(&mut self, target: DownloadState) -> Result<DownloadState, CoreError> {
        if Self::can_transition(self.state, target) {
            let prev = self.state;
            self.state = target;
            Ok(prev)
        } else {
            Err(CoreError::InvalidTransition {
                from: self.state,
                to: target,
            })
        }
    }

    /// Applies a typed [`StateTrigger`] event and returns the new [`DownloadState`].
    pub fn apply(&mut self, trigger: StateTrigger) -> Result<DownloadState, CoreError> {
        use DownloadState::{
            AwaitingRefresh, Cancelled, Completed, Failed, Finalizing, Paused, Probing, Running,
            Verifying,
        };
        use StateTrigger::{
            AllBytesFlushed, AuthExpired, FatalError, IntegrityOk, ProbeOk, RefreshSubmitted,
            RenameAndCommitOk, SchedulerAdmit, UserCancel, UserPause, UserResume, UserRetry,
        };

        let next = match (self.state, trigger) {
            (DownloadState::Queued, SchedulerAdmit)
            | (Paused, UserResume)
            | (AwaitingRefresh, RefreshSubmitted)
            | (Failed, UserRetry) => Probing,

            (Probing, ProbeOk) => Running,
            (Probing | Running, AuthExpired) => AwaitingRefresh,
            (DownloadState::Queued | Probing | Running | AwaitingRefresh, UserPause) => Paused,
            (Running, AllBytesFlushed) => Verifying,
            (Verifying, IntegrityOk) => Finalizing,
            (Finalizing, RenameAndCommitOk) => Completed,

            (
                DownloadState::Queued | Probing | Running | Paused | AwaitingRefresh | Failed,
                UserCancel,
            ) => Cancelled,

            (DownloadState::Queued | Probing | Running | Verifying | Finalizing, FatalError) => {
                Failed
            }

            _ => {
                return Err(CoreError::InvalidTransition {
                    from: self.state,
                    to: self.state,
                });
            }
        };

        self.transition_to(next)?;
        Ok(self.state)
    }

    /// Returns `true` for terminal states (`Completed` or `Cancelled`).
    pub const fn is_terminal(&self) -> bool {
        matches!(
            self.state,
            DownloadState::Completed | DownloadState::Cancelled
        )
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const ALL_STATES: [DownloadState; 10] = [
        DownloadState::Queued,
        DownloadState::Probing,
        DownloadState::Running,
        DownloadState::Paused,
        DownloadState::AwaitingRefresh,
        DownloadState::Verifying,
        DownloadState::Finalizing,
        DownloadState::Completed,
        DownloadState::Failed,
        DownloadState::Cancelled,
    ];

    #[test]
    fn happy_path_lifecycle_and_smart_refresh_transitions_succeed() {
        let mut sm = DownloadStateMachine::new(DownloadState::Queued);
        assert_eq!(
            sm.apply(StateTrigger::SchedulerAdmit),
            Ok(DownloadState::Probing)
        );
        assert_eq!(sm.apply(StateTrigger::ProbeOk), Ok(DownloadState::Running));
        assert_eq!(
            sm.apply(StateTrigger::AuthExpired),
            Ok(DownloadState::AwaitingRefresh)
        );
        assert_eq!(
            sm.apply(StateTrigger::RefreshSubmitted),
            Ok(DownloadState::Probing)
        );
        assert_eq!(sm.apply(StateTrigger::ProbeOk), Ok(DownloadState::Running));
        assert_eq!(
            sm.apply(StateTrigger::AllBytesFlushed),
            Ok(DownloadState::Verifying)
        );
        assert_eq!(
            sm.apply(StateTrigger::IntegrityOk),
            Ok(DownloadState::Finalizing)
        );
        assert_eq!(
            sm.apply(StateTrigger::RenameAndCommitOk),
            Ok(DownloadState::Completed)
        );
        assert!(sm.is_terminal());
    }

    #[test]
    fn illegal_transitions_are_rejected_without_mutating_state() {
        let mut sm = DownloadStateMachine::new(DownloadState::Queued);
        assert!(sm.transition_to(DownloadState::Completed).is_err());
        assert_eq!(sm.state(), DownloadState::Queued);

        let mut completed = DownloadStateMachine::new(DownloadState::Completed);
        for target in ALL_STATES {
            assert!(completed.transition_to(target).is_err());
            assert_eq!(completed.state(), DownloadState::Completed);
        }
    }

    proptest! {
        #[test]
        fn random_transition_sequences_never_escape_terminal_or_legal_edges(
            targets in prop::collection::vec(0usize..10, 1..40)
        ) {
            let mut sm = DownloadStateMachine::new(DownloadState::Queued);
            for idx in targets {
                let prev = sm.state();
                let next = ALL_STATES[idx];
                let res = sm.transition_to(next);
                if DownloadStateMachine::can_transition(prev, next) {
                    prop_assert!(res.is_ok());
                    prop_assert_eq!(sm.state(), next);
                } else {
                    prop_assert!(res.is_err());
                    prop_assert_eq!(sm.state(), prev);
                }
            }
        }
    }
}
