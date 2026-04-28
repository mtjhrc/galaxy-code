#![cfg(unix)]

mod common;

use std::os::unix::fs::symlink;
use std::process::Command;

use anyhow::Context;
use anyhow::Result;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use galaxy_code_acp_protocol::FsCopyParams;
use galaxy_code_acp_protocol::FsCreateDirectoryParams;
use galaxy_code_acp_protocol::FsGetMetadataParams;
use galaxy_code_acp_protocol::FsReadDirectoryParams;
use galaxy_code_acp_protocol::FsReadFileParams;
use galaxy_code_acp_protocol::FsRemoveParams;
use galaxy_code_acp_protocol::FsWriteFileParams;
use galaxy_code_executor_client::ExecServerClient;
use galaxy_code_executor_client::RemoteExecServerConnectArgs;
use galaxy_code_utils_absolute_path::AbsolutePathBuf;
use pretty_assertions::assert_eq;
use tempfile::TempDir;

use common::exec_server::ExecServerHarness;
use common::exec_server::exec_server;

struct FileSystemContext {
    client: ExecServerClient,
    _server: ExecServerHarness,
}

async fn create_file_system_context() -> Result<FileSystemContext> {
    let server = exec_server().await?;
    let client = ExecServerClient::connect_websocket(RemoteExecServerConnectArgs::new(
        server.websocket_url().to_string(),
        "executor-test".to_string(),
    ))
    .await?;
    Ok(FileSystemContext {
        client,
        _server: server,
    })
}

fn absolute_path(path: std::path::PathBuf) -> AbsolutePathBuf {
    assert!(
        path.is_absolute(),
        "path must be absolute: {}",
        path.display()
    );
    match AbsolutePathBuf::try_from(path) {
        Ok(path) => path,
        Err(err) => panic!("path should be absolute: {err}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn file_system_get_metadata_returns_expected_fields() -> Result<()> {
    let context = create_file_system_context().await?;

    let tmp = TempDir::new()?;
    let file_path = tmp.path().join("note.txt");
    std::fs::write(&file_path, "hello")?;

    let response = context
        .client
        .fs_get_metadata(FsGetMetadataParams {
            path: absolute_path(file_path),
        })
        .await
        .context("fs_get_metadata")?;
    assert_eq!(response.is_directory, false);
    assert_eq!(response.is_file, true);
    assert!(response.modified_at_ms > 0);

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn file_system_methods_cover_surface_area() -> Result<()> {
    let context = create_file_system_context().await?;

    let tmp = TempDir::new()?;
    let source_dir = tmp.path().join("source");
    let nested_dir = source_dir.join("nested");
    let source_file = source_dir.join("root.txt");
    let nested_file = nested_dir.join("note.txt");
    let copied_dir = tmp.path().join("copied");
    let copied_file = tmp.path().join("copy.txt");

    context
        .client
        .fs_create_directory(FsCreateDirectoryParams {
            path: absolute_path(nested_dir.clone()),
            recursive: Some(true),
        })
        .await
        .context("create_directory")?;

    context
        .client
        .fs_write_file(FsWriteFileParams {
            path: absolute_path(nested_file.clone()),
            data_base64: STANDARD.encode(b"hello from trait"),
        })
        .await
        .context("write nested file")?;
    context
        .client
        .fs_write_file(FsWriteFileParams {
            path: absolute_path(source_file),
            data_base64: STANDARD.encode(b"hello from source root"),
        })
        .await
        .context("write source file")?;

    let read_response = context
        .client
        .fs_read_file(FsReadFileParams {
            path: absolute_path(nested_file.clone()),
        })
        .await
        .context("read nested file")?;
    let nested_file_contents = STANDARD.decode(read_response.data_base64)?;
    assert_eq!(nested_file_contents, b"hello from trait");

    context
        .client
        .fs_copy(FsCopyParams {
            source_path: absolute_path(nested_file),
            destination_path: absolute_path(copied_file.clone()),
            recursive: false,
        })
        .await
        .context("copy file")?;
    assert_eq!(std::fs::read_to_string(copied_file)?, "hello from trait");

    context
        .client
        .fs_copy(FsCopyParams {
            source_path: absolute_path(source_dir.clone()),
            destination_path: absolute_path(copied_dir.clone()),
            recursive: true,
        })
        .await
        .context("copy dir")?;
    assert_eq!(
        std::fs::read_to_string(copied_dir.join("nested").join("note.txt"))?,
        "hello from trait"
    );

    let dir_response = context
        .client
        .fs_read_directory(FsReadDirectoryParams {
            path: absolute_path(source_dir),
        })
        .await
        .context("read_directory")?;
    let mut entries = dir_response.entries;
    entries.sort_by(|left, right| left.file_name.cmp(&right.file_name));
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].file_name, "nested");
    assert_eq!(entries[0].is_directory, true);
    assert_eq!(entries[0].is_file, false);
    assert_eq!(entries[1].file_name, "root.txt");
    assert_eq!(entries[1].is_directory, false);
    assert_eq!(entries[1].is_file, true);

    context
        .client
        .fs_remove(FsRemoveParams {
            path: absolute_path(copied_dir.clone()),
            recursive: Some(true),
            force: Some(true),
        })
        .await
        .context("remove")?;
    assert!(!copied_dir.exists());

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn file_system_copy_rejects_directory_without_recursive() -> Result<()> {
    let context = create_file_system_context().await?;

    let tmp = TempDir::new()?;
    let source_dir = tmp.path().join("source");
    std::fs::create_dir_all(&source_dir)?;

    let error = context
        .client
        .fs_copy(FsCopyParams {
            source_path: absolute_path(source_dir),
            destination_path: absolute_path(tmp.path().join("dest")),
            recursive: false,
        })
        .await;
    let error = match error {
        Ok(_) => panic!("copy should fail"),
        Err(error) => error,
    };
    assert!(
        error
            .to_string()
            .contains("fs/copy requires recursive: true when sourcePath is a directory"),
        "unexpected error: {error}"
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn file_system_copy_rejects_copying_directory_into_descendant() -> Result<()> {
    let context = create_file_system_context().await?;

    let tmp = TempDir::new()?;
    let source_dir = tmp.path().join("source");
    std::fs::create_dir_all(source_dir.join("nested"))?;

    let error = context
        .client
        .fs_copy(FsCopyParams {
            source_path: absolute_path(source_dir.clone()),
            destination_path: absolute_path(source_dir.join("nested").join("copy")),
            recursive: true,
        })
        .await;
    let error = match error {
        Ok(_) => panic!("copy should fail"),
        Err(error) => error,
    };
    assert!(
        error
            .to_string()
            .contains("fs/copy cannot copy a directory to itself or one of its descendants"),
        "unexpected error: {error}"
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn file_system_copy_preserves_symlinks_in_recursive_copy() -> Result<()> {
    let context = create_file_system_context().await?;

    let tmp = TempDir::new()?;
    let source_dir = tmp.path().join("source");
    let nested_dir = source_dir.join("nested");
    let copied_dir = tmp.path().join("copied");
    std::fs::create_dir_all(&nested_dir)?;
    symlink("nested", source_dir.join("nested-link"))?;

    context
        .client
        .fs_copy(FsCopyParams {
            source_path: absolute_path(source_dir),
            destination_path: absolute_path(copied_dir.clone()),
            recursive: true,
        })
        .await
        .context("copy")?;

    let copied_link = copied_dir.join("nested-link");
    let metadata = std::fs::symlink_metadata(&copied_link)?;
    assert!(metadata.file_type().is_symlink());
    assert_eq!(
        std::fs::read_link(copied_link)?,
        std::path::PathBuf::from("nested")
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn file_system_copy_ignores_unknown_special_files_in_recursive_copy() -> Result<()> {
    let context = create_file_system_context().await?;

    let tmp = TempDir::new()?;
    let source_dir = tmp.path().join("source");
    let copied_dir = tmp.path().join("copied");
    std::fs::create_dir_all(&source_dir)?;
    std::fs::write(source_dir.join("note.txt"), "hello")?;

    let fifo_path = source_dir.join("named-pipe");
    let output = Command::new("mkfifo").arg(&fifo_path).output()?;
    if !output.status.success() {
        anyhow::bail!(
            "mkfifo failed: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout).trim(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }

    context
        .client
        .fs_copy(FsCopyParams {
            source_path: absolute_path(source_dir),
            destination_path: absolute_path(copied_dir.clone()),
            recursive: true,
        })
        .await
        .context("copy")?;

    assert_eq!(
        std::fs::read_to_string(copied_dir.join("note.txt"))?,
        "hello"
    );
    assert!(!copied_dir.join("named-pipe").exists());

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn file_system_copy_rejects_standalone_fifo_source() -> Result<()> {
    let context = create_file_system_context().await?;

    let tmp = TempDir::new()?;
    let fifo_path = tmp.path().join("named-pipe");
    let output = Command::new("mkfifo").arg(&fifo_path).output()?;
    if !output.status.success() {
        anyhow::bail!(
            "mkfifo failed: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout).trim(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }

    let error = context
        .client
        .fs_copy(FsCopyParams {
            source_path: absolute_path(fifo_path),
            destination_path: absolute_path(tmp.path().join("copied")),
            recursive: false,
        })
        .await;
    let error = match error {
        Ok(_) => panic!("copy should fail"),
        Err(error) => error,
    };
    assert!(
        error
            .to_string()
            .contains("fs/copy only supports regular files, directories, and symlinks"),
        "unexpected error: {error}"
    );

    Ok(())
}
