//! Rules for `recover`: which recovery changes are legal and how a recover plans a launch.

use crate::state::{AttachFacts, AttachPlan, Recovery, Runtime, plan_attach};

/// Tells whether the recovery value may change from `from` to `to` after the boot check.
///
/// `InterruptedWork` goes only to `Recovering` or `None`. Boot classification is a separate rule.
pub fn can_change_recovery(from: Recovery, to: Recovery) -> bool {
    matches!(
        (from, to),
        (Recovery::Resumable | Recovery::InterruptedWork, Recovery::Recovering | Recovery::None)
            | (Recovery::Recovering, Recovery::None)
    )
}

/// The recovery value after a recover starts a runtime. A change the rules forbid keeps the old value.
pub fn recovery_on_recover(from: Recovery) -> Recovery {
    if can_change_recovery(from, Recovery::Recovering) { Recovery::Recovering } else { from }
}

/// The recovery value after the user leaves a task paused. A change the rules forbid keeps the old value.
pub fn recovery_on_leave(from: Recovery) -> Recovery {
    if can_change_recovery(from, Recovery::Resumable) { Recovery::Resumable } else { from }
}

/// `Recovering` ends once the runtime is `Live`, because Claude reported again.
pub fn recovery_after_hook(recovery: Recovery, runtime: Runtime) -> Recovery {
    if recovery == Recovery::Recovering && runtime == Runtime::Live { Recovery::None } else { recovery }
}

/// Plans a recover. It is the attach plan without the refusal for interrupted work, because the user decided.
///
/// A done task is refused. A `Starting` or `Live` runtime with a session is never replaced.
pub fn plan_recover(f: AttachFacts) -> AttachPlan {
    let recovery = if f.recovery == Recovery::InterruptedWork { Recovery::Recovering } else { f.recovery };
    plan_attach(AttachFacts { recovery, ..f })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{ClaudeArg, Refusal};
    use crate::task::Lifecycle;

    const ALL: [Recovery; 4] = [Recovery::None, Recovery::Resumable, Recovery::InterruptedWork, Recovery::Recovering];

    fn facts(runtime: Runtime, recovery: Recovery, session_exists: bool) -> AttachFacts {
        AttachFacts { lifecycle: Lifecycle::Open, recovery, runtime, session_exists, claude_started: true }
    }

    #[test]
    fn interrupted_work_goes_only_to_recovering_or_none() {
        for to in ALL {
            let want = matches!(to, Recovery::Recovering | Recovery::None);
            assert_eq!(can_change_recovery(Recovery::InterruptedWork, to), want, "{to:?}");
        }
    }

    #[test]
    fn leave_never_clears_interrupted_work() {
        assert_eq!(recovery_on_leave(Recovery::InterruptedWork), Recovery::InterruptedWork);
    }

    #[test]
    fn recover_sets_recovering_only_where_the_rules_allow() {
        assert_eq!(recovery_on_recover(Recovery::InterruptedWork), Recovery::Recovering);
        assert_eq!(recovery_on_recover(Recovery::Resumable), Recovery::Recovering);
        assert_eq!(recovery_on_recover(Recovery::None), Recovery::None);
        assert_eq!(recovery_on_recover(Recovery::Recovering), Recovery::Recovering);
    }

    #[test]
    fn recovering_ends_when_the_runtime_is_live() {
        assert_eq!(recovery_after_hook(Recovery::Recovering, Runtime::Live), Recovery::None);
        assert_eq!(recovery_after_hook(Recovery::Recovering, Runtime::Starting), Recovery::Recovering);
        assert_eq!(recovery_after_hook(Recovery::InterruptedWork, Runtime::Live), Recovery::InterruptedWork);
    }

    #[test]
    fn a_recover_resumes_interrupted_work_instead_of_refusing() {
        let want = AttachPlan::Resume { claude: ClaudeArg::Resume, stale_session: false };
        assert_eq!(plan_recover(facts(Runtime::Interrupted, Recovery::InterruptedWork, false)), want);
    }

    #[test]
    fn a_recover_never_replaces_a_starting_or_live_session() {
        for runtime in [Runtime::Starting, Runtime::Live] {
            assert_eq!(plan_recover(facts(runtime, Recovery::InterruptedWork, true)), AttachPlan::Return);
        }
    }

    #[test]
    fn a_recover_kills_an_existing_session_only_when_not_starting_or_live() {
        let want = AttachPlan::Resume { claude: ClaudeArg::Resume, stale_session: true };
        for runtime in [Runtime::Paused, Runtime::Interrupted, Runtime::None] {
            assert_eq!(plan_recover(facts(runtime, Recovery::InterruptedWork, true)), want, "{runtime}");
        }
    }

    #[test]
    fn a_recover_on_a_done_task_is_refused() {
        let f = AttachFacts { lifecycle: Lifecycle::Done, ..facts(Runtime::None, Recovery::None, false) };
        assert_eq!(plan_recover(f), AttachPlan::Refuse(Refusal::Done));
    }
}
