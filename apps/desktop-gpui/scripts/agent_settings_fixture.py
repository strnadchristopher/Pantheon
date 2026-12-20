"""Settings the window reads and edits through the gateway: profiles, plugins, skills and MCP connections.

The state stays on the fixture (``fixture.profiles``, ``fixture.connections``, ``fixture.plugin_inventory``);
this lane answers the RPCs over it from one method -> handler table.
"""


class AgentSettingsLane:
    SKILLS = {"Productivity": ["calendar", "notes"], "Development": ["code-review"]}
    MCP_DEFAULT = {"url": "https://example.invalid/mcp"}

    def __init__(self, fixture):
        self.fixture = fixture
        self.handlers = {
            "plugins.list": lambda p: {"plugins": []},
            "plugins.manage": lambda p: self.fixture.plugin_inventory(p),
            "skills.manage": lambda p: {"skills": self.SKILLS},
            "profiles.list": lambda p: {"profiles": list(self.fixture.profiles.values())},
            "profiles.describe": lambda p: self.fixture.profiles[p["name"]],
            "profiles.create": self.create_profile,
            "profiles.configure": self.configure_profile,
            "mcp.servers.list": lambda p: {"servers": list(self.fixture.connections.values())},
            "mcp.catalog": self.mcp_catalog,
            "mcp.servers.add": self.add_connection,
            "mcp.servers.remove": self.remove_connection,
        }

    def request(self, method, p):
        handler = self.handlers.get(method)
        return None if handler is None else handler(p)

    def create_profile(self, p):
        if p["name"] in self.fixture.profiles:
            raise ValueError("Profile already exists")
        self.fixture.profiles[p["name"]] = {**p, "model": "mock-model"}
        return {"ok": True}

    def configure_profile(self, p):
        self.fixture.profiles[p["name"]].update(p)
        return {"ok": True}

    def mcp_catalog(self, p):
        return {"servers": [{"name": "parity-files", "description": "Synthetic file inventory",
                             "installed": "parity-files" in self.fixture.connections, "requires": []}]}

    def add_connection(self, p):
        name = p["name"]
        self.fixture.connections[name] = {"name": name, "enabled": True, "transport": "http",
                                          **p.get("config", self.MCP_DEFAULT)}
        return {"ok": True}

    def remove_connection(self, p):
        del self.fixture.connections[p["name"]]
        return {"ok": True}
