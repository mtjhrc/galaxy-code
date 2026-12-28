//! Permission changes always address the session and immutable executor ID
//! returned by the backend, including when a display name has been reused.
use galaxy_code_protocol::ThreadId;
use glxy_sdk::custom_requests::ExecutorPermission;
use glxy_sdk::custom_requests::ExecutorPermissionChange;
use glxy_sdk::custom_requests::ExecutorPermissionInfo;

use super::ChatWidget;
use super::SelectionItem;
use super::SelectionViewParams;
use super::standard_popup_hint_line;
use crate::app_event::AppEvent;

fn label(mode: ExecutorPermission) -> &'static str {
    match mode {
        ExecutorPermission::Ask => "Ask every time",
        ExecutorPermission::Allow => "Allow all",
    }
}

impl ChatWidget {
    pub(crate) fn show_executor_permissions(
        &mut self,
        thread_id: ThreadId,
        targets: Vec<ExecutorPermissionInfo>,
    ) {
        if targets.is_empty() {
            self.add_info_message("No executors attached to this session.".into(), None);
            return;
        }
        let items = targets
            .into_iter()
            .map(|target| SelectionItem {
                name: target.name.clone(),
                description: Some(format!("{} · {}", label(target.permission), target.root)),
                actions: vec![Box::new(move |tx| {
                    tx.send(AppEvent::ChooseExecutorPermission {
                        thread_id,
                        target: target.clone(),
                    })
                })],
                dismiss_on_select: true,
                ..Default::default()
            })
            .collect();
        self.bottom_pane.show_selection_view(SelectionViewParams {
            title: Some("Executor permissions".into()),
            subtitle: Some("Select an executor to change its permissions for this session.".into()),
            items,
            footer_hint: Some(standard_popup_hint_line()),
            ..Default::default()
        });
    }

    pub(crate) fn choose_executor_permission(
        &mut self,
        thread_id: ThreadId,
        target: ExecutorPermissionInfo,
    ) {
        let items = [
            (
                ExecutorPermission::Ask,
                "Approve each operation, including reads.",
            ),
            (
                ExecutorPermission::Allow,
                "Run commands, edit files and use MCPs without asking.",
            ),
        ]
        .into_iter()
        .map(|(permission, description)| {
            let executor = target.executor.clone();
            SelectionItem {
                name: label(permission).into(),
                description: Some(description.into()),
                is_current: permission == target.permission,
                actions: vec![Box::new(move |tx| {
                    tx.send(AppEvent::ExecutorPermissions {
                        thread_id,
                        change: Some(ExecutorPermissionChange {
                            executor: executor.clone(),
                            permission,
                        }),
                    })
                })],
                dismiss_on_select: true,
                ..Default::default()
            }
        })
        .collect();
        self.bottom_pane.show_selection_view(SelectionViewParams {
            title: Some(format!("Permissions for {}", target.name)),
            subtitle: Some(format!(
                "{} · {} via {}",
                target.root, target.executor, target.via
            )),
            items,
            footer_note: Some(
                "Allow all does not create a sandbox. Check the executor’s isolation first.".into(),
            ),
            footer_hint: Some(standard_popup_hint_line()),
            ..Default::default()
        });
    }
}
