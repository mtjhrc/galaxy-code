import json as _json
def tools(query=""):
    return _json.loads(_tools(query))

async def call(name, arguments=None, **kwargs):
    if arguments is not None and kwargs:
        raise TypeError("Pass a dictionary or keyword arguments")
    payload = {"name": name, "arguments": kwargs if arguments is None else arguments}
    return _json.loads(await _call(_json.dumps(payload)))

async def _answer(ticket):
    return _json.loads(_wait_for_model(ticket))

def yield_to_model(data):
    return _answer(_post_to_model(_json.dumps(data)))


class Executor:
    def __init__(self, info):
        self.id = info["executor"]
        self.name = info["name"]

    async def call(self, name, **kwargs):
        return await call(name, executor=self.id, **kwargs)

    async def read_file(self, path, **options):
        return await self.call("read", path=path, **options)

    async def write_file(self, path, content):
        return await self.call("write", path=path, content=content)

    async def edit(self, path, before, after):
        return await self.call("edit", path=path, before=before, after=after)

    async def apply_patch(self, patch):
        return await self.call("apply_patch", patch=patch)

    async def list_files(self, path="."):
        return await self.call("list_files", path=path)

    async def search(self, query, path="."):
        return await self.call("search", query=query, path=path)

    async def shell(self, command, **options):
        return await self.call("shell", command=command, **options)

    async def cd(self, path):
        return await self.call("cd", path=path)

    async def close_editor(self, path, action):
        return await self.call("close_editor", path=path, action=action)

    async def process_read(self, process, **options):
        return await self.call("process_read", process=process, **options)

    async def process_write(self, process, input):
        return await self.call("process_write", process=process, input=input)

    async def process_stop(self, process):
        return await self.call("process_stop", process=process)

    async def attach_mcp(self, name, command=None, *, url=None, workdir=None):
        if (command is None) == (url is None):
            raise ValueError("Provide either an MCP command or a URL")
        if url is not None:
            if workdir is not None:
                raise ValueError("workdir requires a stdio command")
            endpoint = {"transport": "http", "url": url}
        else:
            if isinstance(command, str):
                command = [command]
            endpoint = {"transport": "stdio", "command": command}
            if workdir is not None:
                endpoint["workdir"] = workdir
        endpoint["executor"] = self.id
        endpoint["name"] = name
        info = await call("connect_mcp", endpoint)
        return MCP(info, "attached")

    async def transfer_to(self, other, source, destination, overwrite=False):
        return await call("transfer", from_executor=self.id, to_executor=other.id,
                          source=source, destination=destination, overwrite=overwrite)


async def get_executor(name_or_id):
    inventory = await call("list_executors")
    matches = [item for item in inventory
               if name_or_id in (item["name"], item["executor"])]
    if not matches:
        raise ValueError(f"Unknown executor: {name_or_id}")
    if len(matches) > 1:
        raise ValueError(f"Ambiguous executor name or ID: {name_or_id}")
    return Executor(matches[0])


def _mcp_method(full_name):
    async def invoke(**kwargs):
        return await call(full_name, kwargs)
    return invoke


class MCP:
    def __init__(self, info, source):
        self.info = info
        self.source = source
        configured = info["name"] if source == "configured" else None
        self._prefix = ("" if configured else "mcp_") + info["name"] + "__"
        self.schemas = {}
        for tool in tools(self._prefix):
            if tool.get("configured_server") != configured:
                continue
            full_name = tool["name"]
            if full_name.startswith(self._prefix):
                method = full_name[len(self._prefix):]
                self.schemas[method] = tool
                if not method.startswith("_") and not hasattr(self, method):
                    setattr(self, method, _mcp_method(full_name))

    async def call(self, tool, **kwargs):
        if tool not in self.schemas:
            raise ValueError(f"Unknown MCP tool: {tool}. Inspect dir(server) and server.schemas.")
        return await call(self._prefix + tool, kwargs)

    async def detach(self):
        if self.source != "attached":
            raise ValueError("Configured MCP servers cannot be detached")
        return await call("disconnect_mcp", {"name": self.info["name"]})


async def get_mcp(name):
    inventory = await call("list_mcp")
    if name in inventory["configured"]:
        return MCP({"name": name}, "configured")
    for item in inventory["attachments"]:
        if item["name"] == name:
            return MCP(item, "attached")
    raise ValueError(f"Unknown MCP server: {name}")


def dir(obj):
    if not isinstance(obj, MCP):
        raise TypeError("dir() in code mode expects an MCP handle")
    attrs = ["call", "info", "schemas", "source", "detach"]
    return sorted(attrs + [
        name for name in obj.schemas
        if not name.startswith("_") and name not in attrs
    ])
