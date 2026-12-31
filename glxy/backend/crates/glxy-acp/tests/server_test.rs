use crate::common_tests;
use crate::common_tests::fixtures::run_test;
use crate::common_tests::fixtures::server::AcpServerConnection;
use crate::common_tests::run_close_session;
use crate::common_tests::run_config_mcp;
use crate::common_tests::run_config_option_model_set;
use crate::common_tests::run_delete_session;
use crate::common_tests::run_fs_read_text_file_true;
use crate::common_tests::run_fs_write_text_file_false;
use crate::common_tests::run_fs_write_text_file_true;
use crate::common_tests::run_initialize_doesnt_hit_provider;
use crate::common_tests::run_list_sessions;
use crate::common_tests::run_load_model;
use crate::common_tests::run_load_permission_denied;
use crate::common_tests::run_load_session_error;
use crate::common_tests::run_load_session_mcp;
use crate::common_tests::run_model_list;
use crate::common_tests::run_model_set_error_session_not_found;
use crate::common_tests::run_new_session_returns_initial_config;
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
use crate::tests_config_option_set_error;

tests_config_option_set_error!(AcpServerConnection);

#[test]
fn test_config_mcp() {
    run_test(async { run_config_mcp::<AcpServerConnection>().await });
}

#[test]
fn test_list_sessions() {
    run_test(async { run_list_sessions::<AcpServerConnection>().await });
}

#[test]
fn test_close_session() {
    run_test(async { run_close_session::<AcpServerConnection>().await });
}

#[test]
fn test_config_option_model_set() {
    run_test(async { run_config_option_model_set::<AcpServerConnection>().await });
}

#[test]
fn test_delete_session() {
    run_test(async { run_delete_session::<AcpServerConnection>().await });
}

#[test]
fn test_fs_read_text_file_true() {
    run_test(async { run_fs_read_text_file_true::<AcpServerConnection>().await });
}

#[test]
#[ignore = "requires a connected executor; tool router has no in-process fallback (see sub-task 8)"]
fn test_fs_write_text_file_false() {
    run_test(async { run_fs_write_text_file_false::<AcpServerConnection>().await });
}

#[test]
#[ignore = "requires a connected executor; tool router has no in-process fallback (see sub-task 8)"]
fn test_fs_write_text_file_true() {
    run_test(async { run_fs_write_text_file_true::<AcpServerConnection>().await });
}

#[test]
fn test_initialize_doesnt_hit_provider() {
    run_test(async { run_initialize_doesnt_hit_provider::<AcpServerConnection>().await });
}

#[test]
fn test_load_permission_denied() {
    run_test(async { run_load_permission_denied::<AcpServerConnection>().await });
}

#[test]
fn test_load_model() {
    run_test(async { run_load_model::<AcpServerConnection>().await });
}

#[test]
fn test_load_session_error_session_not_found() {
    run_test(async { run_load_session_error::<AcpServerConnection>().await });
}

#[test]
fn test_load_session_mcp() {
    run_test(async { run_load_session_mcp::<AcpServerConnection>().await });
}

#[test]
fn test_model_list() {
    run_test(async { run_model_list::<AcpServerConnection>().await });
}

#[test]
fn test_new_session_returns_initial_config() {
    run_test(async { run_new_session_returns_initial_config::<AcpServerConnection>().await });
}

#[test]
fn test_model_set_error_session_not_found() {
    run_test(async { run_model_set_error_session_not_found::<AcpServerConnection>().await });
}

#[test]
fn test_permission_persistence() {
    run_test(async { run_permission_persistence::<AcpServerConnection>().await });
}

#[test]
fn test_prompt_basic() {
    run_test(async { run_prompt_basic::<AcpServerConnection>().await });
}

#[test]
fn test_prompt_error_session_not_found() {
    run_test(async { run_prompt_error::<AcpServerConnection>().await });
}

#[test]
fn test_prompt_image() {
    run_test(async { run_prompt_image::<AcpServerConnection>().await });
}

#[test]
fn test_prompt_image_attachment() {
    run_test(async { run_prompt_image_attachment::<AcpServerConnection>().await });
}

#[test]
fn test_prompt_mcp() {
    run_test(async { run_prompt_mcp::<AcpServerConnection>().await });
}

#[test]
fn test_prompt_model_mismatch() {
    run_test(async { run_prompt_model_mismatch::<AcpServerConnection>().await });
}

#[test]
#[ignore = "skill injection now requires a connected executor; no executor in unit tests"]
fn test_prompt_skill() {
    run_test(async { run_prompt_skill::<AcpServerConnection>().await });
}

#[test]
#[ignore = "requires a connected executor; tool router has no in-process fallback (see sub-task 8)"]
fn test_shell_terminal_false() {
    run_test(async { run_shell_terminal_false::<AcpServerConnection>().await });
}

#[test]
#[ignore = "requires a connected executor; tool router has no in-process fallback (see sub-task 8)"]
fn test_shell_terminal_true() {
    run_test(async { run_shell_terminal_true::<AcpServerConnection>().await });
}
