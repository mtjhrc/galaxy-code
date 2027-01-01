use std::path::Path;
use std::path::PathBuf;

use galaxy_code_executor_protocol::ReadProjectHintsParams;
use galaxy_code_executor_protocol::ReadProjectHintsResponse;
use pretty_assertions::assert_eq;

use super::FileSystemHandler;

fn hints_params(root: &Path) -> ReadProjectHintsParams {
    ReadProjectHintsParams {
        root: root.to_path_buf(),
    }
}

#[tokio::test]
async fn read_project_hints_returns_agents_md_contents() {
    let temp_dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(temp_dir.path().join("AGENTS.md"), "# Hints\n").expect("write AGENTS.md");

    let response = FileSystemHandler::default()
        .read_project_hints(hints_params(temp_dir.path()))
        .await
        .expect("hints response");

    assert_eq!(
        response,
        ReadProjectHintsResponse {
            content: Some("# Hints\n".to_string()),
        }
    );
}

#[tokio::test]
async fn read_project_hints_returns_none_when_agents_md_is_missing() {
    let temp_dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(temp_dir.path().join("README.md"), "unrelated").expect("write README.md");

    let response = FileSystemHandler::default()
        .read_project_hints(hints_params(temp_dir.path()))
        .await
        .expect("hints response");

    assert_eq!(response, ReadProjectHintsResponse { content: None });
}

#[tokio::test]
async fn read_project_hints_ignores_subdirectory_agents_md() {
    let temp_dir = tempfile::tempdir().expect("temp dir");
    let nested_dir = temp_dir.path().join("nested");
    std::fs::create_dir(&nested_dir).expect("create nested dir");
    std::fs::write(nested_dir.join("AGENTS.md"), "# Nested\n").expect("write nested AGENTS.md");

    let response = FileSystemHandler::default()
        .read_project_hints(hints_params(temp_dir.path()))
        .await
        .expect("hints response");

    assert_eq!(response, ReadProjectHintsResponse { content: None });
}

#[tokio::test]
async fn read_project_hints_rejects_invalid_utf8_contents() {
    let temp_dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(temp_dir.path().join("AGENTS.md"), [0xff_u8, 0xfe, 0x00])
        .expect("write invalid UTF-8");

    let error = FileSystemHandler::default()
        .read_project_hints(hints_params(temp_dir.path()))
        .await
        .expect_err("invalid UTF-8 contents should fail");

    assert_eq!(error.code, -32603);
    assert!(
        error.message.contains("not valid UTF-8"),
        "unexpected error message: {}",
        error.message
    );
}

#[tokio::test]
async fn read_project_hints_propagates_missing_root_errors() {
    let temp_dir = tempfile::tempdir().expect("temp dir");
    let missing_root = temp_dir.path().join("missing");

    let error = FileSystemHandler::default()
        .read_project_hints(hints_params(&missing_root))
        .await
        .expect_err("missing root should fail");

    assert_eq!(error.code, -32603);
}

#[tokio::test]
async fn read_project_hints_rejects_non_directory_roots() {
    let temp_dir = tempfile::tempdir().expect("temp dir");
    let file_root = temp_dir.path().join("file.txt");
    std::fs::write(&file_root, "not a directory").expect("write file");

    let error = FileSystemHandler::default()
        .read_project_hints(hints_params(&file_root))
        .await
        .expect_err("file root should fail");

    assert_eq!(error.code, -32600);
    assert!(
        error.message.contains("not a directory"),
        "unexpected error message: {}",
        error.message
    );
}

#[tokio::test]
async fn read_project_hints_rejects_relative_roots() {
    let error = FileSystemHandler::default()
        .read_project_hints(ReadProjectHintsParams {
            root: PathBuf::from("relative/root"),
        })
        .await
        .expect_err("relative root should fail");

    assert_eq!(error.code, -32600);
    assert!(
        error.message.contains("absolute root path"),
        "unexpected error message: {}",
        error.message
    );
}
