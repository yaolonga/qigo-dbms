use crate::{
    frame::{self, Frame},
    tools, Executor, Server,
};
use serde_json::{json, Map, Value};
use std::io::{self, BufRead, Write};

const PROTOCOLS: [&str; 2] = ["2025-11-25", "2025-06-18"];

#[derive(PartialEq, Eq)]
pub(crate) enum Phase {
    New,
    Initializing,
    Ready,
}

pub(crate) enum RpcError {
    Parse,
    InvalidRequest,
    MethodNotFound,
    InvalidParams,
    Internal,
    NotInitialized,
}

impl RpcError {
    fn reply(self, id: Value) -> Value {
        let (code, message) = match self {
            Self::Parse => (-32700, "Parse error"),
            Self::InvalidRequest => (-32600, "Invalid Request"),
            Self::MethodNotFound => (-32601, "Method not found"),
            Self::InvalidParams => (-32602, "Invalid params"),
            Self::Internal => (-32603, "Internal error"),
            Self::NotInitialized => (-32002, "Server not initialized"),
        };
        json!({"jsonrpc":"2.0", "id":id, "error":{"code":code,"message":message}})
    }
}

// Only omission defaults to an empty object. Metadata never reaches a tool.
fn parse_params(value: Option<Value>) -> Option<Map<String, Value>> {
    let mut params = match value {
        None => Map::new(),
        Some(Value::Object(params)) => params,
        Some(_) => return None,
    };
    if params.remove("_meta").is_some_and(|meta| !meta.is_object()) {
        return None;
    }
    Some(params)
}

fn nonempty(value: &Value) -> bool {
    value.as_str().is_some_and(|s| !s.trim().is_empty())
}

impl<E: Executor, W: Write> Server<E, W> {
    /// Process one session until EOF. Each frame and reply is one JSON line.
    pub fn serve(&mut self, mut input: impl BufRead, mut output: impl Write) -> io::Result<()> {
        let mut line = Vec::new();
        loop {
            let reply = match frame::read(&mut input, &mut line)? {
                Frame::Eof => return Ok(()),
                Frame::Oversized => Some(RpcError::InvalidRequest.reply(Value::Null)),
                Frame::Message => match serde_json::from_slice(&line) {
                    Ok(message) => self.dispatch(message)?,
                    Err(_) => Some(RpcError::Parse.reply(Value::Null)),
                },
            };
            if let Some(reply) = reply {
                serde_json::to_writer(&mut output, &reply)?;
                output.write_all(b"\n")?;
                output.flush()?;
            }
        }
    }

    fn dispatch(&mut self, mut message: Value) -> io::Result<Option<Value>> {
        let Some(object) = message.as_object_mut() else {
            return Ok(Some(RpcError::InvalidRequest.reply(Value::Null)));
        };
        // A missing ID denotes a notification. An explicit null is an invalid ID.
        let id = match object.remove("id") {
            None => None,
            Some(id) if id.is_string() || id.is_i64() || id.is_u64() => Some(id),
            Some(_) => return Ok(Some(RpcError::InvalidRequest.reply(Value::Null))),
        };
        let Some(Value::String(method)) = object.remove("method") else {
            return Ok(Some(RpcError::InvalidRequest.reply(id.unwrap_or_default())));
        };
        if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
            || !tools::valid_name(&method)
            || object.contains_key("error")
            || object.contains_key("result")
        {
            return Ok(Some(RpcError::InvalidRequest.reply(id.unwrap_or_default())));
        }
        let Some(params) = parse_params(object.remove("params")) else {
            return Ok(id.map(|id| RpcError::InvalidParams.reply(id)));
        };
        let Some(id) = id else {
            // Notifications can never trigger a tool or receive a reply.
            if method == "notifications/initialized"
                && params.is_empty()
                && self.phase == Phase::Initializing
            {
                self.phase = Phase::Ready;
            }
            return Ok(None);
        };

        let result = match method.as_str() {
            "ping" if params.is_empty() => Ok(json!({})),
            "ping" => Err(RpcError::InvalidParams),
            "initialize" => self.initialize(&Value::Object(params)),
            "tools/list" | "tools/call" if self.phase != Phase::Ready => {
                Err(RpcError::NotInitialized)
            }
            "tools/list" if params.is_empty() => Ok(tools::list()),
            "tools/list" => Err(RpcError::InvalidParams),
            "tools/call" => self.call(Value::Object(params))?,
            _ => Err(RpcError::MethodNotFound),
        };
        Ok(Some(match result {
            Ok(value) => json!({"jsonrpc":"2.0","id":id,"result":value}),
            Err(error) => error.reply(id),
        }))
    }

    fn initialize(&mut self, params: &Value) -> Result<Value, RpcError> {
        if self.phase != Phase::New {
            return Err(RpcError::InvalidRequest);
        }
        if !nonempty(&params["protocolVersion"])
            || !params["capabilities"].is_object()
            || !nonempty(&params["clientInfo"]["name"])
            || !nonempty(&params["clientInfo"]["version"])
        {
            return Err(RpcError::InvalidParams);
        }
        let version = PROTOCOLS.into_iter()
            .find(|v| params["protocolVersion"] == *v)
            .unwrap_or(PROTOCOLS[0]);
        self.phase = Phase::Initializing;
        Ok(json!({
            "protocolVersion":version,
            "capabilities":{"tools":{"listChanged":false}},
            "serverInfo":{"name":"db-mcp","version":env!("CARGO_PKG_VERSION")}
        }))
    }
}
