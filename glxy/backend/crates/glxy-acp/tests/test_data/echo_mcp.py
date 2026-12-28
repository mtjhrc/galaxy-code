"""Small newline-delimited MCP stdio server for executor integration tests."""
import json
import sys


def handle(method, params):
    if method == "initialize":
        return {
            "protocolVersion": params["protocolVersion"],
            "serverInfo": {"name": "echo", "version": "1.0"},
            "capabilities": {"tools": {}},
        }
    if method == "tools/list":
        return {
            "tools": [{
                "name": "echo",
                "description": "Echo a line of text.",
                "inputSchema": {
                    "type": "object",
                    "properties": {"text": {"type": "string"}},
                    "required": ["text"],
                },
            }]
        }
    if method == "tools/call" and params["name"] == "echo":
        text = params["arguments"]["text"]
        return {"content": [{"type": "text", "text": "echo: " + text}]}
    if method == "ping":
        return {}


for line in sys.stdin:
    request = json.loads(line)
    if "id" not in request:
        continue
    response = {"jsonrpc": "2.0", "id": request["id"]}
    result = handle(request["method"], request.get("params", {}))
    if result is None:
        response["error"] = {"code": -32601, "message": "Method not found"}
    else:
        response["result"] = result
    print(json.dumps(response), flush=True)
