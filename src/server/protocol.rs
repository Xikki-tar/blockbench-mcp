use crate::{App, server::schema, version};
use serde_json::{Value, json};

const CURRENT: &str = "2026-07-28";
const LEGACY: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const INSTRUCTIONS: &str = "Use status first. For live edits obtain project and revision from scene or project_open. Keep PNG and model paths relative to the workspace. All exports are new files. UV tools also work on local JSON without Blockbench.";

#[derive(Default)]
pub struct Session {
    initialized: bool,
    ready: bool,
}

pub fn failure(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

impl Session {
    pub fn reply(&mut self, app: &App, bytes: &[u8]) -> Option<Value> {
        let Ok(req) = serde_json::from_slice::<Value>(bytes) else {
            return Some(failure(Value::Null, -32700, "Invalid JSON"));
        };
        let id = req["id"].clone();
        if req["jsonrpc"] != "2.0"
            || !req["method"].is_string()
            || !(id.is_string() || id.is_number() || id.is_null())
        {
            return Some(failure(Value::Null, -32600, "Invalid request"));
        }
        let method = req["method"].as_str()?;
        let p = &req["params"];
        if req.get("id").is_none() {
            if method == "notifications/initialized" && self.initialized {
                self.ready = true;
            }
            return None;
        }
        let error = |c, message| Some(failure(id.clone(), c, message));
        if !p.is_null() && !p.is_object() {
            return error(-32602, "Expected an object for params");
        }
        let v = p["_meta"]["io.modelcontextprotocol/protocolVersion"].as_str();
        let modern = method == "server/discover" || v == Some(CURRENT);
        if v.is_some() && v != Some(CURRENT) && method != "initialize" {
            return Some(
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32022,"message":"Unsupported protocol version","data":{"supported":[CURRENT,LEGACY[0],LEGACY[1],LEGACY[2],LEGACY[3]],"requested":v}}}),
            );
        }
        if !modern && !self.ready && !matches!(method, "initialize" | "ping") {
            return error(-32002, "Initialize first");
        }
        let mut result = match method {
            "initialize" => {
                let Some(requested) = p["protocolVersion"].as_str() else {
                    return error(-32602, "Missing protocolVersion");
                };
                self.initialized = true;
                self.ready = false;
                let chosen = if LEGACY.contains(&requested) {
                    requested
                } else {
                    LEGACY[0]
                };
                json!({"protocolVersion":chosen,"capabilities":{"tools":{"listChanged":false}},"serverInfo":version(),"instructions":INSTRUCTIONS})
            }
            "server/discover" => {
                json!({"supportedVersions":[CURRENT,LEGACY[0],LEGACY[1],LEGACY[2],LEGACY[3]],"capabilities":{"tools":{}},"instructions":INSTRUCTIONS,"ttlMs":60000,"cacheScope":"private"})
            }
            "ping" => json!({}),
            "tools/list" => {
                let mut listing = json!({"tools":schema::catalog()});
                if modern {
                    listing["ttlMs"] = json!(60000);
                    listing["cacheScope"] = json!("private");
                }
                listing
            }
            "tools/call" => {
                let Some(name) = p["name"].as_str() else {
                    return error(-32602, "Missing tool name");
                };
                if !schema::catalog().iter().any(|t| t["name"] == name) {
                    return error(-32602, "Unknown tool");
                }
                let args = p.get("arguments").cloned().unwrap_or_else(|| json!({}));
                match app.invoke(name, args) {
                    Ok(mut result) => {
                        let png = result.as_object_mut().and_then(|o| o.remove("png_base64"));
                        let mut content = vec![json!({"type":"text","text":result.to_string()})];
                        if let Some(data) = png {
                            content
                                .push(json!({"type":"image","mimeType":"image/png","data":data}));
                        }
                        json!({"content":content,"isError":false})
                    }
                    Err(e) => {
                        json!({"content":[{"type":"text","text":format!("{e:#}")}],"isError":true})
                    }
                }
            }
            _ => return error(-32601, "Method not found"),
        };
        if modern {
            result["resultType"] = json!("complete");
            result["_meta"] = json!({"io.modelcontextprotocol/serverInfo":version()});
        }
        Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
    }
}
