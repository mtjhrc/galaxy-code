use galaxy_code_executor_protocol::inspect::Inspect;
use galaxy_code_executor_protocol::inspect::METHOD;
use galaxy_code_executor_protocol::inspect::Matches;

use super::ExecServerClient;
use super::ExecServerError;

impl ExecServerClient {
    pub async fn inspect(&self, params: Inspect) -> Result<Matches, ExecServerError> {
        Ok(self.inner.client.call(METHOD, &params).await?)
    }
}
