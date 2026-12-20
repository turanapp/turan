#!/usr/bin/env python3
"""One JSON request on stdin; one JSON response on stdout; logs on stderr."""
import json
from pathlib import Path
import sys


def handle(request):
    if request.get("api_version") != 1 or request.get("command") != "greet":
        raise ValueError("Unsupported API version or command")

    name = request["query"] or "world"
    preferences = request.get("preferences", {})
    prefix = preferences.get("greeting", "Hello")
    punctuation = "." if preferences.get("style") == "formal" else "!"
    def greet(person):
        text = f"{prefix}, {person}{punctuation}"
        if preferences.get("uppercase", False):
            text = text.upper()
        return " ".join([text] * int(preferences.get("repeat", 1)))
    greeting = greet(name)
    if request["type"] == "view":
        view_id = request.get("view_id")
        if view_id == "root":
            return {"type": "list", "title": "Hello Turan", "items": [
                {"id": "about", "title": "Greeting details", "action": {"type": "view", "view_id": "details"}},
                {"id": "compose", "title": "Compose a greeting", "action": {"type": "view", "view_id": "compose"}},
                {"id": "copy", "title": greeting, "action": {"type": "copy", "text": greeting}},
            ]}
        if view_id == "details":
            return {"type": "detail", "title": "Greeting details", "markdown": f"# Your greeting\n\n{greeting}\n\nChange the greeting in **Settings → Plugins → Configure**."}
        if view_id == "compose":
            return {"type": "form", "title": "Compose a greeting", "fields": [
                {"id": "name", "label": "Name", "type": "text", "required": True, "default": name}
            ], "action_id": "compose", "submit_label": "Create greeting"}
        raise ValueError("Unknown view")
    if request["type"] == "submit" and request.get("view_id") == "compose" and request.get("action_id") == "compose":
        return {"type": "detail", "title": "Greeting created", "markdown": greet(request["values"]["name"])}
    if request["type"] == "query":
        # Query handling has no side effects. Actions run only after selection.
        return {
            "items": [
                {
                    "id": "workspace", "title": "Open Hello Turan", "subtitle": "Lists, details, and forms",
                    "action": {"type": "view", "view_id": "root"},
                },
                {
                    "id": "copy-greeting",
                    "title": greeting,
                    "subtitle": "Copy this greeting",
                    "action": {"type": "copy", "text": greeting},
                },
                {
                    "id": "open-docs",
                    "title": "Open Turan developer documentation",
                    "subtitle": "Open the plugin guide in your browser",
                    "action": {
                        "type": "open_url",
                        "url": "https://github.com/turanapp/turan/blob/development/docs/plugins.md",
                    },
                },
                {
                    "id": "save-greeting",
                    "title": "Save greeting to a file",
                    "subtitle": "Write last-greeting.txt in this plugin's folder",
                    "action": {"type": "run", "action_id": "save-greeting"},
                },
            ]
        }
    if request["type"] == "action" and request.get("action_id") == "save-greeting":
        Path("last-greeting.txt").write_text(greeting + "\n", encoding="utf-8")
        return {"ok": True}
    raise ValueError("Unknown request type or action")


if __name__ == "__main__":
    try:
        print(json.dumps(handle(json.loads(sys.stdin.readline())), ensure_ascii=False))
    except (ValueError, KeyError, OSError) as error:
        print(str(error), file=sys.stderr)
        sys.exit(1)
