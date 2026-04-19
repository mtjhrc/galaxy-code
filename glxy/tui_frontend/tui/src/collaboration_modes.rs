use galaxy_code_protocol::config_types::CollaborationModeMask;
use galaxy_code_protocol::config_types::ModeKind;
use galaxy_code_protocol::openai_models::ModelPreset;

fn filtered_presets(available_models: &[ModelPreset]) -> Vec<CollaborationModeMask> {
    let _ = available_models;
    vec![
        CollaborationModeMask {
            name: "Default".to_string(),
            mode: Some(ModeKind::Default),
            model: None,
            reasoning_effort: None,
            developer_instructions: None,
        },
        CollaborationModeMask {
            name: "Plan".to_string(),
            mode: Some(ModeKind::Plan),
            model: None,
            reasoning_effort: None,
            developer_instructions: None,
        },
    ]
    .into_iter()
    .filter(|mask| mask.mode.is_some_and(ModeKind::is_tui_visible))
    .collect()
}

pub(crate) fn presets_for_tui(available_models: &[ModelPreset]) -> Vec<CollaborationModeMask> {
    filtered_presets(available_models)
}

pub(crate) fn default_mask(available_models: &[ModelPreset]) -> Option<CollaborationModeMask> {
    let presets = filtered_presets(available_models);
    presets
        .iter()
        .find(|mask| mask.mode == Some(ModeKind::Default))
        .cloned()
        .or_else(|| presets.into_iter().next())
}

pub(crate) fn mask_for_kind(
    available_models: &[ModelPreset],
    kind: ModeKind,
) -> Option<CollaborationModeMask> {
    if !kind.is_tui_visible() {
        return None;
    }
    filtered_presets(available_models)
        .into_iter()
        .find(|mask| mask.mode == Some(kind))
}

/// Cycle to the next collaboration mode preset in list order.
pub(crate) fn next_mask(
    available_models: &[ModelPreset],
    current: Option<&CollaborationModeMask>,
) -> Option<CollaborationModeMask> {
    let presets = filtered_presets(available_models);
    if presets.is_empty() {
        return None;
    }
    let current_kind = current.and_then(|mask| mask.mode);
    let next_index = presets
        .iter()
        .position(|mask| mask.mode == current_kind)
        .map_or(0, |idx| (idx + 1) % presets.len());
    presets.get(next_index).cloned()
}

pub(crate) fn default_mode_mask(
    available_models: &[ModelPreset],
) -> Option<CollaborationModeMask> {
    mask_for_kind(available_models, ModeKind::Default)
}

pub(crate) fn plan_mask(available_models: &[ModelPreset]) -> Option<CollaborationModeMask> {
    mask_for_kind(available_models, ModeKind::Plan)
}
