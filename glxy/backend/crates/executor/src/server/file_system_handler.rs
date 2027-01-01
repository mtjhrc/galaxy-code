use std::io;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use galaxy_code_acp_protocol::FsCopyParams;
use galaxy_code_acp_protocol::FsCopyResponse;
use galaxy_code_acp_protocol::FsCreateDirectoryParams;
use galaxy_code_acp_protocol::FsCreateDirectoryResponse;
use galaxy_code_acp_protocol::FsGetMetadataParams;
use galaxy_code_acp_protocol::FsGetMetadataResponse;
use galaxy_code_acp_protocol::FsReadDirectoryEntry;
use galaxy_code_acp_protocol::FsReadDirectoryParams;
use galaxy_code_acp_protocol::FsReadDirectoryResponse;
use galaxy_code_acp_protocol::FsReadFileParams;
use galaxy_code_acp_protocol::FsReadFileResponse;
use galaxy_code_acp_protocol::FsRemoveParams;
use galaxy_code_acp_protocol::FsRemoveResponse;
use galaxy_code_acp_protocol::FsWriteFileParams;
use galaxy_code_acp_protocol::FsWriteFileResponse;
use galaxy_code_acp_protocol::JSONRPCErrorError;
use galaxy_code_executor_protocol::ReadProjectHintsParams;
use galaxy_code_executor_protocol::ReadProjectHintsResponse;

use crate::file_system::CopyOptions;
use crate::file_system::CreateDirectoryOptions;
use crate::file_system::RemoveOptions;
use crate::local_file_system::LocalFileSystem;
use crate::rpc::internal_error;
use crate::rpc::invalid_request;

#[derive(Clone, Default)]
pub(crate) struct FileSystemHandler {
    file_system: LocalFileSystem,
}

impl FileSystemHandler {
    pub(crate) async fn read_file(
        &self,
        params: FsReadFileParams,
    ) -> Result<FsReadFileResponse, JSONRPCErrorError> {
        let bytes = self
            .file_system
            .read_file(&params.path)
            .await
            .map_err(map_fs_error)?;
        Ok(FsReadFileResponse {
            data_base64: STANDARD.encode(bytes),
        })
    }

    pub(crate) async fn write_file(
        &self,
        params: FsWriteFileParams,
    ) -> Result<FsWriteFileResponse, JSONRPCErrorError> {
        let bytes = STANDARD.decode(params.data_base64).map_err(|err| {
            invalid_request(format!(
                "fs/writeFile requires valid base64 dataBase64: {err}"
            ))
        })?;
        self.file_system
            .write_file(&params.path, bytes)
            .await
            .map_err(map_fs_error)?;
        Ok(FsWriteFileResponse {})
    }

    pub(crate) async fn create_directory(
        &self,
        params: FsCreateDirectoryParams,
    ) -> Result<FsCreateDirectoryResponse, JSONRPCErrorError> {
        self.file_system
            .create_directory(
                &params.path,
                CreateDirectoryOptions {
                    recursive: params.recursive.unwrap_or(true),
                },
            )
            .await
            .map_err(map_fs_error)?;
        Ok(FsCreateDirectoryResponse {})
    }

    pub(crate) async fn get_metadata(
        &self,
        params: FsGetMetadataParams,
    ) -> Result<FsGetMetadataResponse, JSONRPCErrorError> {
        let metadata = self
            .file_system
            .get_metadata(&params.path)
            .await
            .map_err(map_fs_error)?;
        Ok(FsGetMetadataResponse {
            is_directory: metadata.is_directory,
            is_file: metadata.is_file,
            created_at_ms: metadata.created_at_ms,
            modified_at_ms: metadata.modified_at_ms,
        })
    }

    pub(crate) async fn read_directory(
        &self,
        params: FsReadDirectoryParams,
    ) -> Result<FsReadDirectoryResponse, JSONRPCErrorError> {
        let entries = self
            .file_system
            .read_directory(&params.path)
            .await
            .map_err(map_fs_error)?;
        Ok(FsReadDirectoryResponse {
            entries: entries
                .into_iter()
                .map(|entry| FsReadDirectoryEntry {
                    file_name: entry.file_name,
                    is_directory: entry.is_directory,
                    is_file: entry.is_file,
                })
                .collect(),
        })
    }

    pub(crate) async fn remove(
        &self,
        params: FsRemoveParams,
    ) -> Result<FsRemoveResponse, JSONRPCErrorError> {
        self.file_system
            .remove(
                &params.path,
                RemoveOptions {
                    recursive: params.recursive.unwrap_or(true),
                    force: params.force.unwrap_or(true),
                },
            )
            .await
            .map_err(map_fs_error)?;
        Ok(FsRemoveResponse {})
    }

    pub(crate) async fn copy(
        &self,
        params: FsCopyParams,
    ) -> Result<FsCopyResponse, JSONRPCErrorError> {
        self.file_system
            .copy(
                &params.source_path,
                &params.destination_path,
                CopyOptions {
                    recursive: params.recursive,
                },
            )
            .await
            .map_err(map_fs_error)?;
        Ok(FsCopyResponse {})
    }

    pub(crate) async fn read_project_hints(
        &self,
        params: ReadProjectHintsParams,
    ) -> Result<ReadProjectHintsResponse, JSONRPCErrorError> {
        if !params.root.is_absolute() {
            return Err(invalid_request(format!(
                "fs/readProjectHints requires an absolute root path: {}",
                params.root.display()
            )));
        }
        let content = self
            .file_system
            .read_project_hints(&params.root)
            .await
            .map_err(map_fs_error)?;
        Ok(ReadProjectHintsResponse { content })
    }
}

fn map_fs_error(err: io::Error) -> JSONRPCErrorError {
    if err.kind() == io::ErrorKind::InvalidInput {
        invalid_request(err.to_string())
    } else {
        internal_error(err.to_string())
    }
}

#[cfg(test)]
mod tests;
