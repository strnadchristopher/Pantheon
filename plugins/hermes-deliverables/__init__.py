"""Hermes Deliverables: one tool that declares and updates a chat's outcome for Hermes Desktop's Deliverables panel.

Hermes imports this folder as a package and calls register(ctx). The tool is stateless (deliverable.py); the panel is
drawn from its calls in the transcript, so a resumed chat redraws it with no store here.
"""

from .deliverable import NAME, SCHEMA, TOOLSET, deliverable, prompt_rule

# Desktop gets one line on when to publish; other surfaces get one line telling the model not to call the tool.
PROMPT_MAX_CHARS = 200


def register(ctx):
    ctx.register_tool(name=NAME, toolset=TOOLSET, schema=SCHEMA, handler=deliverable)
    ctx.register_system_prompt_section("hermes-deliverables", prompt_rule, max_chars=PROMPT_MAX_CHARS)
