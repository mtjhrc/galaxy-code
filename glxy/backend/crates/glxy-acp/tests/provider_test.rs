use crate::common_tests::fixtures::provider::AcpProviderConnection;
use crate::common_tests::fixtures::run_test;
use crate::common_tests::run_close_session;
use crate::common_tests::run_config_mcp;
use crate::common_tests::run_delete_session;
use crate::common_tests::run_fs_read_text_file_true;
use crate::common_tests::run_fs_write_text_file_false;
use crate::common_tests::run_fs_write_text_file_true;
use crate::common_tests::run_load_model;
use crate::common_tests::run_load_permission_denied;
use crate::common_tests::run_load_session_error;
use crate::common_tests::run_load_session_mcp;
use crate::common_tests::run_model_list;
use crate::common_tests::run_permission_persistence;
use crate::common_tests::run_prompt_basic;
use crate::common_tests::run_prompt_error;
use crate::common_tests::run_prompt_image;
use crate::common_tests::run_prompt_image_attachment;
use crate::common_tests::run_prompt_mcp;
use crate::common_tests::run_prompt_model_mismatch;
use crate::common_tests::run_prompt_skill;
use crate::common_tests::run_shell_terminal_false;
use crate::common_tests::run_shell_terminal_true;

#[test]
fn test_config_mcp() {
    run_test(async { run_config_mcp::<AcpProviderConnection>().await });
}

#[test]
fn test_close_session() {
    run_test(async { run_close_session::<AcpProviderConnection>().await });
}

#[test]
#[ignore = "the ACP provider does not expose session/delete"]
fn test_delete_session() {
    run_test(async { run_delete_session::<AcpProviderConnection>().await });
}

#[test]
#[ignore = "provider is a plug-in to the glxy CLI, UI and terminal clients, none of which handle buffered changes to files"]
fn test_fs_read_text_file_true() {
    run_test(async { run_fs_read_text_file_true::<AcpProviderConnection>().await });
}

#[test]
#[ignore = "requires a connected executor; tool router has no in-process fallback (see sub-task 8)"]
fn test_fs_write_text_file_false() {
    run_test(async { run_fs_write_text_file_false::<AcpProviderConnection>().await });
}

#[test]
#[ignore = "provider is a plug-in to the glxy CLI, UI and terminal clients, none of which handle buffered changes to files"]
fn test_fs_write_text_file_true() {
    run_test(async { run_fs_write_text_file_true::<AcpProviderConnection>().await });
}

#[test]
#[ignore = "TODO: implement load_session in ACP provider"]
fn test_load_permission_denied() {
    run_test(async { run_load_permission_denied::<AcpProviderConnection>().await });
}

#[test]
#[ignore = "TODO: implement load_session in ACP provider"]
fn test_load_model() {
    run_test(async { run_load_model::<AcpProviderConnection>().await });
}

#[test]
#[ignore = "TODO: implement load_session in ACP provider"]
fn test_load_session_error_session_not_found() {
    run_test(async { run_load_session_error::<AcpProviderConnection>().await });
}

#[test]
#[ignore = "TODO: implement load_session in ACP provider"]
fn test_load_session_mcp() {
    run_test(async { run_load_session_mcp::<AcpProviderConnection>().await });
}

#[test]
fn test_model_list() {
    run_test(async { run_model_list::<AcpProviderConnection>().await });
}

#[test]
fn test_permission_persistence() {
    run_test(async { run_permission_persistence::<AcpProviderConnection>().await });
}

#[test]
fn test_prompt_basic() {
    run_test(async { run_prompt_basic::<AcpProviderConnection>().await });
}

#[test]
#[ignore = "ensure_session lazy-creates sessions so deleted ones reappear"]
fn test_prompt_error_session_not_found() {
    run_test(async { run_prompt_error::<AcpProviderConnection>().await });
}

#[test]
fn test_prompt_image() {
    run_test(async { run_prompt_image::<AcpProviderConnection>().await });
}

#[test]
fn test_prompt_image_attachment() {
    run_test(async { run_prompt_image_attachment::<AcpProviderConnection>().await });
}

#[test]
fn test_prompt_mcp() {
    run_test(async { run_prompt_mcp::<AcpProviderConnection>().await });
}

#[test]
fn test_prompt_model_mismatch() {
    run_test(async { run_prompt_model_mismatch::<AcpProviderConnection>().await });
}

#[test]
#[ignore = "skill injection now requires a connected executor; no executor in unit tests"]
fn test_prompt_skill() {
    run_test(async { run_prompt_skill::<AcpProviderConnection>().await });
}

#[test]
#[ignore = "requires a connected executor; tool router has no in-process fallback (see sub-task 8)"]
fn test_shell_terminal_false() {
    run_test(async { run_shell_terminal_false::<AcpProviderConnection>().await });
}

#[test]
#[ignore = "provider does not handle terminal delegation requests"]
fn test_shell_terminal_true() {
    run_test(async { run_shell_terminal_true::<AcpProviderConnection>().await });
}
