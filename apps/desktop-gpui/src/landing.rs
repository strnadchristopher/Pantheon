//! Portal discovery and chat-stage tokens from the shipped desktop styles.
pub const LEADING_INSET: f32 = 32.;
pub const LANDING_GUTTER: f32 = 16.;
pub const LANDING_WIDTH: f32 = 640.;
pub const CONVERSATION_WIDTH: f32 = 960.;
pub const COMPOSER_INSET: f32 = 20.;
pub const COMPOSER_ROW: f32 = 18.;
pub const COMPOSER_GAP: f32 = 16.;
pub const COMPOSER_PADDING: f32 = 16.;
pub const COMPOSER_CARD_MIN: f32 = 146.;
pub const COMPOSER_EDGE: f32 = 2.;
pub const COMPOSER_FLOOR: f32 = 30.;
pub const CHAT_TEXT: f32 = 14.;
pub const CHAT_LINE: f32 = CHAT_TEXT * 1.6;
pub const PROMPT_CLEARANCE: f32 = 12.;
pub const TURN_GAP: f32 = 30. - PROMPT_CLEARANCE;
pub const DOCK_GRAB_MARGIN: f32 = 5.;
pub const LANDING_TALL: f32 = 544.;
pub const LANDING_CENTER_RISE: f32 = 15.;
pub const WELCOME_TOP: f32 = 85.;
pub const WELCOME_BOTTOM: f32 = 40.;
pub const PORTAL_SCROLLBAR: f32 = 8.;
pub const GROUP_GAP: f32 = 24.;
pub const HEADING_GAP: f32 = 12.;
pub const FIRST_GREETING_GAP: f32 = 108.;
pub const WELCOME_ROW_MIN: f32 = 64.;
pub const DISPLAY_SIZE: f32 = 40.;
pub const DISPLAY_LINE: f32 = 48.;
pub const BODY: f32 = 14.;
pub const CAPTION: f32 = 12.;
pub const EYEBROW: &str = "HERMES AGENT";
pub const WELCOME: &str = "Welcome to Hermes";
pub const WELCOME_SUBTITLE: &str =
    "Give it a task. It learns how you work and keeps going while you’re away.";
pub const LANDING_SUBTITLE: &str = "What would you like your agent to work on?";
/// The one quiet line in a blank chat's thread area.
pub const BLANK_CHAT_HINT: &str = "Ask anything · Enter to send · Shift+Enter for a new line";
pub const FIRST_PLACEHOLDER: &str = "Give Hermes a task";
pub const RETURNING_PLACEHOLDER: &str = "Give your agent a task";

pub const RAIL_WIDTH: f32 = 56.;
pub const COMPACT_WIDTH: f32 = 640.;
pub const FRAME_INSET: f32 = 6.;
pub const FRAME_BORDER: f32 = 1.;
pub const CHAT_BAR_HEIGHT: f32 = 48.;
pub const DROPDOWN_GAP: f32 = 8.;
pub const DROPDOWN_PADDING: f32 = 8.;
/// Electron's desktop caption-button fallback before the host reports WCO.
pub const CAPTION_RESERVE: f32 = 144.;
const STATUS_FLOOR: f32 = 40.;
const SHORT_WINDOW: f32 = 480.;

#[derive(Clone, Copy)]
pub struct ShellGeometry {
    pub rail: f32,
    pub inset: f32,
    pub floor: f32,
    pub border: f32,
    pub stage_width: f32,
    pub stage_height: f32,
}

/// Portal's layout cover and the inner stage share these bounds. The sidebar
/// sash sits on the seam and consumes no space in the split. The MVP shell
/// drops Portal's far-left rail.
pub fn shell_geometry(width: f32, height: f32, sidebar: f32, status_open: bool) -> ShellGeometry {
    portal_geometry(width, height, sidebar, status_open, !crate::mvp::MVP)
}

fn portal_geometry(
    width: f32,
    height: f32,
    sidebar: f32,
    status_open: bool,
    with_rail: bool,
) -> ShellGeometry {
    let desktop = width >= COMPACT_WIDTH;
    let rail = if desktop && with_rail { RAIL_WIDTH } else { 0. };
    // The full Portal shell floats the stage as an inset, bordered, rounded card.
    // The MVP shell (no rail) is flush: no inset, no border (so no radius/shadow),
    // and the floor exists only to hold an open status bar.
    let framed = desktop && with_rail;
    let inset = if framed { FRAME_INSET } else { 0. };
    let border = if framed { FRAME_BORDER } else { 0. };
    let floor = if desktop && height > SHORT_WINDOW && status_open {
        STATUS_FLOOR
    } else {
        inset
    };
    ShellGeometry {
        rail,
        inset,
        floor,
        border,
        stage_width: (width - rail - inset - 2. * border - sidebar).max(0.),
        stage_height: (height - inset - floor - 2. * border - CHAT_BAR_HEIGHT).max(0.),
    }
}

pub fn dropdown_origin(
    (viewport_width, viewport_height): (f32, f32),
    [left, top, right, bottom]: [f32; 4],
    (width, height): (f32, f32),
    align_end: bool,
) -> (f32, f32) {
    let padding = DROPDOWN_PADDING;
    let x = if align_end { right - width } else { left };
    let above = top - DROPDOWN_GAP;
    let below = bottom + DROPDOWN_GAP;
    let y = if above - height < padding && viewport_height - below > above {
        below
    } else {
        above - height
    };
    (
        x.clamp(padding, (viewport_width - width - padding).max(padding)),
        y.clamp(padding, (viewport_height - height - padding).max(padding)),
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Place {
    Chats,
    Agents,
    Connections,
    Routines,
}

pub struct PlaceCopy {
    pub place: Place,
    pub label: &'static str,
    pub description: &'static str,
    pub icon: &'static str,
    pub fallback: &'static str,
}

pub const PLACES: [PlaceCopy; 4] = [
    PlaceCopy {
        place: Place::Chats,
        label: "Chats",
        description: "Don’t just ask, assign. e.g. “research my 5 biggest competitors, compare their pricing, cite sources”",
        icon: "message",
        fallback: "",
    },
    PlaceCopy {
        place: Place::Agents,
        label: "Agents",
        description: "A team of experts. Each one gets smarter over time. e.g. a research agent that knows your industry",
        icon: "robot",
        fallback: "",
    },
    PlaceCopy {
        place: Place::Connections,
        label: "Connections",
        description: "Connect your everyday apps. e.g. “check my gmail, add the meeting to my calendar, post the notes in slack and create tasks in Linear”",
        icon: "circle-square",
        fallback: "",
    },
    PlaceCopy {
        place: Place::Routines,
        label: "Routines",
        description: "Set it once. Hermes keeps checking. e.g. a table for 2 opening up, a sold-out item back in stock",
        icon: "clock",
        fallback: "",
    },
];

/// stage.css caps the inside card at 640px; the dock includes the 5px grab margins.
pub fn dock_width(stage: f32) -> f32 {
    (LANDING_WIDTH.min((stage - 2. * LANDING_GUTTER).max(0.)) + 2. * DOCK_GRAB_MARGIN)
        .min(stage.max(0.))
}

pub fn conversation_dock_width(stage: f32) -> f32 {
    ((stage - 2. * LANDING_GUTTER).max(0.) + 2. * DOCK_GRAB_MARGIN).min(stage.max(0.))
}

pub fn conversation_dock_insets(compact: bool, tight_window: bool) -> (f32, f32) {
    if crate::mvp::MVP {
        return (0., 0.);
    }
    portal_conversation_dock_insets(compact, tight_window)
}

fn portal_conversation_dock_insets(compact: bool, tight_window: bool) -> (f32, f32) {
    if compact || tight_window {
        (8., 12.)
    } else {
        (16., COMPOSER_FLOOR)
    }
}

pub fn model_label(model: &str) -> String {
    let name = model.trim().rsplit('/').next().unwrap_or_default();
    // Claude seats list their long-context variants as `claude-sonnet-5-5[1m]`.
    let (name, context) = match name.strip_suffix("[1m]") {
        Some(base) => (base, " 1M"),
        None => (name, ""),
    };
    if let Some(suffix) = name.strip_prefix("gpt-") {
        return format!("GPT-{suffix}{context}");
    }
    let mut words: Vec<String> = Vec::new();
    for word in name.replace('-', " ").split_whitespace() {
        // A dashed version reads as one: `opus-5-5` is Opus 5.5, not Opus 5 5.
        let digits = |text: &str| !text.is_empty() && text.chars().all(|c| c.is_ascii_digit());
        if digits(word)
            && let Some(last) = words.last_mut()
            && last.split('.').all(digits)
            && last.split('.').count() < 3
        {
            last.push('.');
            last.push_str(word);
            continue;
        }
        let mut chars = word.chars();
        let mut capitalized = String::new();
        if let Some(first) = chars.next() {
            capitalized.extend(first.to_uppercase());
            capitalized.push_str(chars.as_str());
        }
        words.push(capitalized);
    }
    words.join(" ") + context
}

#[derive(Clone, Copy)]
pub struct SurfaceColors {
    pub canvas: [f32; 3],
    pub landing: [f32; 3],
    pub conversation: [f32; 3],
    pub composer: [f32; 3],
}

/// CSS color-mix in srgb with transparency uses premultiplied components.
/// Keep the paint translucent until it is drawn over the actual stage.
#[derive(Clone, Copy)]
pub struct Paint {
    premultiplied: [f32; 3],
    alpha: f32,
}

impl Paint {
    const TRANSPARENT: Self = Self {
        premultiplied: [0.; 3],
        alpha: 0.,
    };

    fn mix(self, color: [f32; 3], amount: f32) -> Self {
        Self {
            premultiplied: veil(self.premultiplied, color, amount),
            alpha: self.alpha * (1. - amount) + amount,
        }
    }

    pub fn rgba(self) -> [f32; 4] {
        let [r, g, b] = self.premultiplied.map(|value| value / self.alpha);
        [r, g, b, self.alpha]
    }

    fn over(self, background: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|i| self.premultiplied[i] + background[i] * (1. - self.alpha))
    }
}

const WHITE: [f32; 3] = [1.; 3];
const BLACK: [f32; 3] = [0.; 3];
const BLUE: [f32; 3] = [0., 0., 242. / 255.];

pub fn welcome_card(dark: bool) -> Paint {
    if dark {
        Paint::TRANSPARENT
            .mix(BLUE, 0.20)
            .mix(BLACK, 0.60)
            .mix(WHITE, 0.02)
    } else {
        Paint::TRANSPARENT.mix(WHITE, 0.85)
    }
}

pub fn sidebar_veil(dark: bool) -> Paint {
    if dark {
        Paint::TRANSPARENT
            .mix(BLUE, 0.70)
            .mix(BLACK, 0.85)
            .mix(WHITE, 0.02)
    } else {
        Paint::TRANSPARENT.mix(WHITE, 0.98)
    }
}

pub fn stage_veil(dark: bool) -> Paint {
    if dark {
        Paint::TRANSPARENT
            .mix(BLUE, 0.40)
            .mix(BLACK, 0.80)
            .mix(WHITE, 0.05)
    } else {
        Paint::TRANSPARENT.mix(WHITE, 0.80)
    }
}

fn conversation_veil(dark: bool) -> Paint {
    if dark {
        Paint::TRANSPARENT
            .mix(BLUE, 0.60)
            .mix(BLACK, 0.85)
            .mix(WHITE, 0.05)
    } else {
        Paint::TRANSPARENT.mix(WHITE, 0.96).mix(BLACK, 0.02)
    }
}

fn veil(base: [f32; 3], color: [f32; 3], alpha: f32) -> [f32; 3] {
    std::array::from_fn(|i| base[i] * (1. - alpha) + color[i] * alpha)
}

/// Premultiplied CSS color-mix layers evaluated bottom-up over the no-artwork canvas.
pub fn surfaces(dark: bool) -> SurfaceColors {
    if !dark {
        // The explicit "none" artwork still uses Portal's light artwork ground.
        let canvas = [242. / 255.; 3];
        let landing = stage_veil(false).over(canvas);
        return SurfaceColors {
            canvas,
            landing,
            conversation: conversation_veil(false).over(canvas),
            composer: WHITE,
        };
    }
    let canvas = veil(veil(BLUE, BLACK, 0.94), WHITE, 0.05);
    let landing = stage_veil(true).over(canvas);
    let conversation = conversation_veil(true).over(canvas);
    let composer = veil(
        veil(veil(conversation, BLACK, 0.80), BLUE, 0.10),
        WHITE,
        0.08,
    );
    SurfaceColors {
        canvas,
        landing,
        conversation,
        composer,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropdown_matches_trigger_alignment_and_gap() {
        let viewport = (1280., 860.);
        let trigger = [600., 720., 660., 744.];
        assert_eq!(
            dropdown_origin(viewport, trigger, (288., 152.), false),
            (600., 560.)
        );
        assert_eq!(
            dropdown_origin(viewport, trigger, (208., 168.), true),
            (452., 544.)
        );
    }

    #[test]
    fn dropdown_shifts_at_the_horizontal_edge_and_flips_below() {
        assert_eq!(
            dropdown_origin((360., 480.), [330., 32., 360., 56.], (208., 168.), true),
            (144., 64.)
        );
    }
    #[test]
    fn mvp_shell_has_no_rail() {
        let shell = shell_geometry(1240., 800., 340., true);
        assert_eq!(shell.rail, if crate::mvp::MVP { 0. } else { RAIL_WIDTH });
        assert_eq!(
            shell.stage_width,
            1240. - shell.rail - shell.inset - 2. * shell.border - 340.
        );
    }

    #[test]
    fn mvp_shell_is_flush_to_the_window() {
        // No rail means no floating card: zero inset and border, so the composer
        // meets the window's right edge and (with the status bar closed) its bottom.
        let open = portal_geometry(1240., 800., 340., true, false);
        assert_eq!(
            (open.inset, open.border, open.floor),
            (0., 0., STATUS_FLOOR)
        );
        let closed = portal_geometry(1240., 800., 340., false, false);
        assert_eq!((closed.inset, closed.border, closed.floor), (0., 0., 0.));
        assert_eq!(closed.stage_width, 1240. - 340.);
        // The full shell keeps its framed card.
        let full = portal_geometry(1240., 800., 340., false, true);
        assert_eq!((full.inset, full.border), (FRAME_INSET, FRAME_BORDER));
    }

    #[test]
    fn portal_rail_and_frame_allocate_the_stage_at_the_intro_viewport() {
        let shell = portal_geometry(1280., 860., 340., true, true);
        let left = shell.rail + shell.border + 340.;
        let top = shell.inset + shell.border + CHAT_BAR_HEIGHT;
        assert_eq!(
            [
                left,
                top,
                left + shell.stage_width,
                top + shell.stage_height
            ],
            [397., 55., 1273., 819.]
        );
        assert_eq!(
            left + (shell.stage_width - dock_width(shell.stage_width)) * 0.5,
            510.
        );
        assert_eq!(top + shell.stage_height * 0.5 - LANDING_CENTER_RISE, 422.);
    }

    #[test]
    fn portal_frame_releases_the_status_floor_on_small_or_collapsed_windows() {
        let wide = portal_geometry(1280., 860., 0., false, true);
        let short = portal_geometry(1280., 480., 340., true, true);
        let compact = shell_geometry(639., 900., 0., true);
        assert_eq!((wide.floor, wide.stage_width), (6., 1216.));
        assert_eq!((short.floor, short.stage_height), (6., 418.));
        assert_eq!(
            (
                compact.rail,
                compact.floor,
                compact.border,
                compact.stage_width
            ),
            (0., 0., 0., 639.)
        );
    }
    #[test]
    fn dock_carries_the_grab_margins_and_respects_stage_gutters() {
        assert_eq!(dock_width(854.), 650.);
        assert_eq!(dock_width(500.), 478.);
        assert_eq!(dock_width(8.), 8.);
    }

    #[test]
    fn mvp_conversation_dock_insets_are_zero() {
        let expected = if crate::mvp::MVP {
            (0., 0.)
        } else {
            (16., COMPOSER_FLOOR)
        };
        assert_eq!(conversation_dock_insets(false, false), expected);
        assert_eq!(
            conversation_dock_insets(true, false),
            if crate::mvp::MVP { (0., 0.) } else { (8., 12.) }
        );
    }

    #[test]
    fn expanded_dock_shares_the_transcript_column_and_keeps_its_floor() {
        let shell = portal_geometry(1280., 860., 340., true, true);
        let dock_width = conversation_dock_width(shell.stage_width);
        let (fade, floor) = portal_conversation_dock_insets(false, false);
        let dock_height = fade + COMPOSER_CARD_MIN + COMPOSER_EDGE + floor;
        let stage_left = shell.rail + shell.border + 340.;
        let stage_bottom = shell.inset + shell.border + CHAT_BAR_HEIGHT + shell.stage_height;
        let left = stage_left + (shell.stage_width - dock_width) * 0.5;
        assert_eq!(
            [
                left,
                stage_bottom - dock_height,
                left + dock_width,
                stage_bottom
            ],
            [408., 625., 1262., 819.]
        );
        assert_eq!(
            left + DOCK_GRAB_MARGIN + COMPOSER_INSET,
            stage_left + LANDING_GUTTER + COMPOSER_INSET
        );
        assert_eq!(
            conversation_dock_width(1400.),
            1400. - 2. * LANDING_GUTTER + 2. * DOCK_GRAB_MARGIN
        );
        assert_eq!(portal_conversation_dock_insets(false, true), (8., 12.));
        assert_eq!(portal_conversation_dock_insets(true, false), (8., 12.));
    }

    #[test]
    fn light_no_artwork_uses_the_artwork_ground() {
        // portal-artwork.css selects --portal-artwork-ground-light (#f2f2f2)
        // even when the artwork choice is "none".
        assert_eq!(surfaces(false).canvas, [242. / 255.; 3]);
    }

    #[test]
    fn no_artwork_preserves_distinct_stage_card_and_canvas() {
        fn bytes(rgb: [f32; 3]) -> [u8; 3] {
            rgb.map(|c| (c * 255.).round() as u8)
        }
        let dark = surfaces(true);
        assert_eq!(bytes(dark.canvas), [13, 13, 27]);
        assert_eq!(bytes(dark.landing), [14, 14, 34]);
        assert_eq!(bytes(dark.conversation), [13, 13, 35]);
        assert_eq!(bytes(dark.composer), [23, 23, 48]);
        assert_eq!(bytes(welcome_card(true).over(dark.landing)), [10, 10, 35]);
        assert_eq!(bytes(sidebar_veil(true).over(dark.canvas)), [6, 6, 31]);
        assert_eq!(bytes(surfaces(false).composer), [255; 3]);
    }

    #[test]
    fn portal_veil_tokens_keep_the_transparency_of_their_nested_mixes() {
        let cases = [
            (stage_veil(true), 0.886),
            (sidebar_veil(true), 0.9559),
            (welcome_card(true), 0.6864),
            (stage_veil(false), 0.80),
            (sidebar_veil(false), 0.98),
            (welcome_card(false), 0.85),
        ];
        for (paint, alpha) in cases {
            assert_eq!(
                (paint.rgba()[3] * 10_000.).round(),
                (alpha * 10_000_f32).round()
            );
        }
    }

    #[test]
    fn the_model_label_preserves_the_wire_id_and_formats_its_visible_name() {
        assert_eq!(model_label("mock-model"), "Mock Model");
        assert_eq!(model_label("claude-sonnet-5-5[1m]"), "Claude Sonnet 5.5 1M");
        assert_eq!(model_label("claude-opus-5-5"), "Claude Opus 5.5");
        assert_eq!(model_label("claude-fable-5-2"), "Claude Fable 5.2");
        assert_eq!(
            model_label("claude-3-5-sonnet-20241022"),
            "Claude 3.5 Sonnet 20241022"
        );
        assert_eq!(model_label("gpt-6-luna"), "GPT-6-luna");
        assert_eq!(model_label("provider/gpt-5.5"), "GPT-5.5");
        assert_eq!(model_label("  Gemini 2.5 Pro  "), "Gemini 2.5 Pro");
    }
}
