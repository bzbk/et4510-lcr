//! Minimal JSON-RPC 2.0 plumbing for the MCP stdio transport.

use serde_json::{Value, json};

pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL_ERROR: i64 = -32603;

/// One incoming JSON-RPC message.
#[derive(Debug, Clone)]
pub struct Message {
    pub id: Option<Value>,
    pub method: String,
    pub params: Value,
}

impl Message {
    /// Parses a single line of the stdio transport. Returns `Ok(None)` for
    /// blank lines (which the transport permits between messages).
    pub fn parse(line: &str) -> Result<Option<Self>, RpcError> {
        let line = line.trim();
        if line.is_empty() {
            return Ok(None);
        }
        let value: Value =
            serde_json::from_str(line).map_err(|e| RpcError::new(PARSE_ERROR, e.to_string()))?;
        let id = value.get("id").cloned().filter(|v| !v.is_null());
        let method = value
            .get("method")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new(INVALID_REQUEST, "missing method"))?
            .to_string();
        let params = value.get("params").cloned().unwrap_or(Value::Null);
        Ok(Some(Self { id, method, params }))
    }

    pub fn is_notification(&self) -> bool {
        self.id.is_none()
    }
}

/// A JSON-RPC error.
#[derive(Debug, Clone)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn method_not_found(method: &str) -> Self {
        Self::new(METHOD_NOT_FOUND, format!("method not found: {method}"))
    }

    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(INVALID_PARAMS, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(INTERNAL_ERROR, message)
    }
}

/// Serialises a successful response.
pub fn success(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

/// Serialises an error response.
pub fn failure(id: Option<&Value>, error: &RpcError) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id.cloned().unwrap_or(Value::Null),
        "error": {"code": error.code, "message": error.message}
    })
}

/// Builds the `initialize` result.
pub fn initialize_result(protocol_version: &str, server_name: &str, version: &str) -> Value {
    json!({
        "protocolVersion": protocol_version,
        "capabilities": {
            "tools": {"listChanged": false},
            "resources": {"subscribe": false, "listChanged": false},
            "prompts": {"listChanged": false}
        },
        "serverInfo": {"name": server_name, "version": version},
        "instructions": "East Tester ET4510 LCR meter control. Read lcr://status first, then use lcr_read for measurements and lcr_configure to change test conditions."
    })
}

/// Picks the protocol version to answer with.
///
/// The server is compatible with the 2024-11-05 schema; if the client asks for
/// one of the versions we know, echo it so strict clients stay happy.
pub fn negotiate_protocol_version(requested: Option<&str>) -> String {
    const SUPPORTED: &[&str] = &["2024-11-05", "2025-03-26", "2025-06-18"];
    match requested {
        Some(v) if SUPPORTED.contains(&v) => v.to_string(),
        _ => "2024-11-05".to_string(),
    }
}
