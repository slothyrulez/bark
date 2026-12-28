#!/usr/bin/env python3
"""A stand-in for `hermes`, which answers as Hermes 1.0.8 does. Its settings are JSON, which is YAML too. A file `odd` in the home
names a command that says that all is well and does nothing, and one `fails` names one that fails. For the Python of a Mac too, which
is an old one."""

import json
import os
import shutil
import sys
from pathlib import Path

home, asked = Path(os.environ["HOME"]), " ".join(sys.argv[1:])
with open(home / "calls", "a") as calls:
    print(f"{os.getcwd()} {os.environ.get('HERMES_HOME')}: {asked}", file=calls)
if asked == "--version":
    version = home / "version"
    print(version.read_text() if version.exists() else "Hermes Agent v1.0.8+2146.g73cd2be (2026.9.24) · stable\nPython: 3.14.9")
    sys.exit()

folder = Path(os.environ["HERMES_HOME"])
file, plugin = folder / "config.yaml", folder / "plugins" / "bark"
if (home / "elsewhere").exists():
    file = home / "elsewhere"
is_broken = False
try:
    its = json.loads(file.read_text()) if file.exists() else {}
except ValueError:
    its, is_broken = {}, True
plugins = {"auto_apply": True, "enabled": [], "disabled": [], "entries": {}, **its.get("plugins", {})}


def names(which):
    return (home / which).exists() and (home / which).read_text() == asked


def none(key):
    sys.exit(f"Config key not set: {key}")


def keep():
    file.write_text(json.dumps({**its, "plugins": plugins}))


if names("fails"):
    sys.exit("something is wrong\nand more")
if names("odd"):
    sys.exit()
if is_broken:
    print("Your settings file has a formatting error at line 2.", file=sys.stderr)
if asked == "config path":
    print(file)
elif asked == "config check":
    if is_broken:
        sys.exit("Cannot inspect it: config.yaml is not valid YAML")
elif asked == "config get plugins --json":
    print(json.dumps(plugins))
elif asked == "config get mcp_servers.bark --json":
    if "bark" not in its.get("mcp_servers", {}):
        none("mcp_servers.bark")
    print(json.dumps(its["mcp_servers"]["bark"]))
elif asked == "config set plugins.entries.bark.allow_gateway_injection true":
    plugins["entries"].setdefault("bark", {})["allow_gateway_injection"] = True
    keep()
elif asked == "config unset plugins.entries.bark":
    if not plugins["entries"].pop("bark", None):
        none("plugins.entries.bark")
    keep()
elif asked == "plugins enable bark":
    if not (plugin / "plugin.yaml").exists():
        sys.exit("Plugin 'bark' is not installed or bundled.")
    plugins["enabled"] = sorted({*plugins["enabled"], "bark"})
    plugins["disabled"] = [it for it in plugins["disabled"] if it != "bark"]
    keep()
elif asked == "plugins remove bark":
    if not plugin.is_dir():
        sys.exit("Plugin 'bark' not found")
    shutil.rmtree(plugin)
    for which in ("enabled", "disabled"):
        plugins[which] = [it for it in plugins[which] if it != "bark"]
    plugins["entries"].pop("bark", None)
    keep()
elif asked == "mcp remove bark":
    if its.get("mcp_servers", {}).pop("bark", None) is None:
        print("Server 'bark' not found in config.")
    else:
        keep()
else:
    sys.exit(f"it is not asked for this: {asked}")
