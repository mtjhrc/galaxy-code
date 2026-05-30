use galaxy_code_acp_protocol::JSONRPCError;
use galaxy_code_acp_protocol::JSONRPCErrorError;
use galaxy_code_acp_protocol::JSONRPCMessage;
use galaxy_code_acp_protocol::JSONRPCResponse;
use galaxy_code_acp_protocol::RequestId;
use serde_json::Value;

pub(crate) fn invalid_request(message: String) -> JSONRPCErrorError {
    JSONRPCErrorError {
        code: -32600,
        data: None,
        message,
    }
}

pub(crate) fn invalid_params(message: String) -> JSONRPCErrorError {
    JSONRPCErrorError {
        code: -32602,
        data: None,
        message,
    }
}

pub(crate) fn method_not_found(message: String) -> JSONRPCErrorError {
    JSONRPCErrorError {
        code: -32601,
        data: None,
        message,
    }
}

pub(crate) fn internal_error(message: String) -> JSONRPCErrorError {
    JSONRPCErrorError {
        code: -32603,
        data: None,
        message,
    }
}

pub(crate) fn response_message(
    request_id: RequestId,
    result: Result<Value, JSONRPCErrorError>,
) -> JSONRPCMessage {
    match result {
        Ok(result) => JSONRPCMessage::Response(JSONRPCResponse {
            id: request_id,
            result,
        }),
        Err(error) => JSONRPCMessage::Error(JSONRPCError {
            id: request_id,
            error,
        }),
    }
}

pub(crate) fn invalid_request_message(reason: String) -> JSONRPCMessage {
    JSONRPCMessage::Error(JSONRPCError {
        id: RequestId::Integer(-1),
        error: invalid_request(reason),
    })
}
