# GPUI desktop port: visual acceptance

Christopher accepts slight color differences between Electron and GPUI. Exact RGB equality and the associated dark-canvas dithering are diagnostic, not release requirements. Do not pursue renderer changes solely to match these colors.

Acceptance is about muscle memory and task outcomes, not pixel identity. Keep controls where users expect them; preserve button actions, menu entries/order, opening and dismissal behavior, shortcuts, focus and resulting state. Small spacing, type rasterization or paint differences are acceptable if they do not change usability, layout hierarchy, hit targets or workflows. Use aligned screenshots to spot displaced controls; replay the same user tasks in Electron and GPUI to establish behavioral parity. A screenshot is not proof of behavior. Intro-controls is no longer a reproduced crash on the tested Linux fixture. Archie run `intro-correction.faCHsO` passed XTest checks for menu placement/switching, footer and composer focus, stay-open effort selection before/after session creation, and usage decline. This is not a release or full-app pass.

Evaluate the tradeoff with paired desktop measurements on the same hardware and fixture (e.g. launch to usable input, opening a menu, scrolling a long conversation). Do not count terminal or build benchmarks as proof that the native UI is faster.
