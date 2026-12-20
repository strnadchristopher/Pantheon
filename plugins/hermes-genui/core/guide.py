"""Which block guide the model gets (#42), while the two are measured against each other with evals/run.py.

"menu" (the default): a short menu in the show_blocks description. The model calls show_blocks directly; block_guide
returns the fields and example of a block it hasn't used yet or is unsure of, and a refused block comes back with
its own fields, so one retry fixes it.
"full": every block's fields and example in the show_blocks description.
Set HERMES_GENUI_GUIDE=full before the plugin loads to switch.
"""

import os

GUIDE = "full" if os.environ.get("HERMES_GENUI_GUIDE", "").strip().lower() == "full" else "menu"
