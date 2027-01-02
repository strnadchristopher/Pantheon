"""Named gateway features a client can check in ``gateway.ready`` ``features`` before using them.

A feature is listed only by a socket bound to a session authority (the canonical wire). Older gateways
send no ``features``; a client treats that as an empty list and keeps its previous behaviour.
"""

FEATURES = (
    # G1: no chat listing returns a Project Manager (an exact-ID stored query still resolves one).
    'project_managers_unlisted',
    # G2: session.active_chats / .add / .remove and the active_chats.changed push.
    'active_chats',
    # G3: list rows carry latest / latest_kind; session.latest pushes a running chat's action.
    'session_latest',
    # G4: every failed turn's error_surface has kind + sentence (+ alternatives); prompt.retry_with.
    'turn_failure_kind',
    # A spent subscription opens a hold on the chat (docs/usage-hold-contract.md).
    'usage_hold',
    'retry_with',
    # G5: routines.snapshot / routines.action, needs_you rows, routines.needs_you push, client.presence.
    'routines_needs_you',
    # G5b: routine rows carry title/slug/about and a repair card; ask needs; routines.action repair + ask.
    'routine_repair',
    # G6: voice.live_default; a voice_live open frame with auto_engine: true lets the gateway pick.
    'voice_auto_engine',
    # G7: media.input_modes tells a client whether the chat's model takes audio/video natively.
    'media_input_modes',
    # Oracle's attention list: home.attention (+ .dismiss/.fold/.answer) and the home.attention.changed push.
    'home_attention',
    # home.attention rows and project cards carry goal: text, or null for work that stands alone.
    'thread_goals',
    # home.attention takes work: true and answers one item per ask, Ready for Review included; home.attention.review.
    'work',
    # running rows of home.attention carry progress; session.progress pushes it (gateway/live_progress.py).
    'live_progress',
    # changes.list: what is new in Pantheon, by day, and what the next update brings.
    'changes',
    # The one gate for Needs You / Done (docs/notifications-contract.md): notification.changed, notifications.*.
    'notifications',
    # G8: a seat that cannot run the chat's model is moved (receipt / session.updated route_notice).
    'seat_authority',
    # G9: a cold long chat that could not be compacted fails as compaction_held; prompt.retry_with
    # takes cold_compaction: send | compact.
    'cold_compaction_hold',
    # push.register / push.unregister: routine alerts reach the iPhone app through Apple, open or closed.
    'routine_push',
    # push.activity: the iPhone's Live Activity of all work is updated through Apple.
    'work_activity',
    # routines.chat.resolve: each job's own ongoing chat, opened from the job's details.
    'routine_chat',
    # projects.set_logo / .get_logo: a project's picture, kept by the gateway.
    'project_logos',
)
