const MACOS_TITLEBAR_HEIGHT: f32 = 34.;
const MACOS_TRAFFIC_LIGHT_HEIGHT: f32 = 14.;
pub const MACOS_TRAFFIC_LIGHT_TOP: f32 = (MACOS_TITLEBAR_HEIGHT - MACOS_TRAFFIC_LIGHT_HEIGHT) / 2.;

pub fn titlebar_inset(is_macos: bool, fullscreen: bool) -> f32 {
    if is_macos && !fullscreen {
        MACOS_TITLEBAR_HEIGHT
    } else {
        0.
    }
}

// Rail mark geometry relative to the canvas, below any native titlebar.
pub const RAIL_MARK_SIZE: f32 = 24.;
pub const RAIL_BUTTON_SIZE: f32 = 40.;
pub const RAIL_MARK_TOP: f32 =
    crate::landing::FRAME_INSET + (RAIL_BUTTON_SIZE - RAIL_MARK_SIZE) / 2.;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserves_the_native_titlebar_above_the_rail_only_on_windowed_macos() {
        for (is_macos, fullscreen, expected_inset) in [
            (true, false, 34.),
            (true, true, 0.),
            (false, false, 0.),
            (false, true, 0.),
        ] {
            let inset = titlebar_inset(is_macos, fullscreen);
            let logo_top = inset + RAIL_MARK_TOP;
            assert_eq!(inset, expected_inset);
            if inset > 0. {
                assert_eq!(
                    MACOS_TRAFFIC_LIGHT_TOP * 2. + MACOS_TRAFFIC_LIGHT_HEIGHT,
                    inset
                );
                assert!(logo_top > MACOS_TRAFFIC_LIGHT_TOP + MACOS_TRAFFIC_LIGHT_HEIGHT);
            } else {
                assert_eq!(logo_top, 14.);
            }
        }
    }
}
