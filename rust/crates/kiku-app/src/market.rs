//! The model market's list. Downloads, choices and uninstalls go through `commands`.

use crate::state::AppState;
use kiku_components::MarketView;
use kiku_core::diagnostics::{DependencyCheck, DependencyKind, EnvironmentCheckStatus};
use tauri::State;

/// The current list, without touching the network.
#[tauri::command]
pub(crate) fn model_market(state: State<AppState>) -> Result<MarketView, String> {
    let market = state.coordinator.market().ok_or("model market unavailable")?;
    Ok(crate::tts::attach_windows_card(market.view(&state.coordinator), &state.settings()))
}

/// Checks the online list (at most once a day unless `force`) and returns the result. A failed
/// check is not an error: the previous list stays.
#[tauri::command]
pub(crate) async fn refresh_model_market(state: State<'_, AppState>, force: Option<bool>) -> Result<MarketView, String> {
    let market = state.coordinator.market().ok_or("model market unavailable")?;
    market.refresh(&state.coordinator, force.unwrap_or(false)).await;
    Ok(crate::tts::attach_windows_card(market.view(&state.coordinator), &state.settings()))
}

/// On the environment page, having no model for the selected language is a hint, not a fault.
/// Starting a meeting is still refused by preflight.
pub(crate) fn soften_missing_model(checks: &mut [DependencyCheck]) {
    for c in checks.iter_mut().filter(|c| c.kind == DependencyKind::LocalAsrModel && !c.skipped) {
        if c.status != EnvironmentCheckStatus::Ok {
            c.status = EnvironmentCheckStatus::Warning;
            c.is_required = false;
            c.message_code = Some("EnvMsg.LocalModel.None".into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_local_model_is_only_a_hint() {
        let missing = |kind| DependencyCheck { status: EnvironmentCheckStatus::Missing, is_required: true, ..DependencyCheck::ok(kind, "x") };
        let mut checks = [missing(DependencyKind::LocalAsrModel), missing(DependencyKind::VadModel), DependencyCheck::ok(DependencyKind::LocalAsrModel, "y")];
        soften_missing_model(&mut checks);
        assert_eq!(checks[0].status, EnvironmentCheckStatus::Warning);
        assert_eq!(checks[0].message_code.as_deref(), Some("EnvMsg.LocalModel.None"));
        assert_eq!(checks[1].status, EnvironmentCheckStatus::Missing);
        assert_eq!(checks[2].status, EnvironmentCheckStatus::Ok);
    }
}
