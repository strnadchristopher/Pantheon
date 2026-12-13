//! Pantheon action seals. All measurements are logical pixels; the lettering is
//! drawn from the same tapered strokes as the eye, independent of system fonts.
use gpui::{prelude::*, *};

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Tone {
    Primary,
    Stop,
    Disabled,
}
#[derive(Clone, Copy)]
pub(crate) struct Finish {
    pub tone: Tone,
    pub charged: f32,
    pub pressed: bool,
    pub focused: bool,
    pub release: Option<f32>,
}
fn color(hex: u32) -> Hsla {
    rgb(hex).into()
}
fn wash(a: Hsla, b: Hsla) -> Background {
    linear_gradient(180., linear_color_stop(a, 0.), linear_color_stop(b, 1.))
}
fn shape(
    w: &mut Window,
    origin: Point<Pixels>,
    points: &[(f32, f32)],
    paint: impl Into<Background>,
) {
    let mut path = PathBuilder::fill();
    for (i, &(x, y)) in points.iter().enumerate() {
        let p = origin + point(px(x), px(y));
        if i == 0 {
            path.move_to(p)
        } else {
            path.line_to(p)
        }
    }
    path.close();
    if let Ok(p) = path.build() {
        w.paint_path(p, paint);
    }
}
fn spark(w: &mut Window, o: Point<Pixels>, r: f32, c: Hsla) {
    shape(
        w,
        o,
        &[
            (-r, 0.),
            (-r * 0.2, -r * 0.2),
            (0., -r * 1.45),
            (r * 0.2, -r * 0.2),
            (r, 0.),
            (r * 0.2, r * 0.2),
            (0., r * 1.45),
            (-r * 0.2, r * 0.2),
        ],
        c,
    );
}
fn eye(w: &mut Window, o: Point<Pixels>, r: f32, ink: Hsla, iris: Hsla) {
    for s in [-1., 1.] {
        shape(
            w,
            o,
            &[
                (-r * 1.18, s * r * 0.29),
                (-r * 0.55, -s * r * 0.4),
                (0., -s * r * 0.61),
                (r * 0.52, -s * r * 0.41),
                (r, 0.),
                (r * 0.42, -s * r * 0.25),
                (0., -s * r * 0.36),
                (-r * 0.4, -s * r * 0.26),
            ],
            ink,
        );
    }
    spark(w, o, r * 0.28, iris);
    for s in [-1., 1.] {
        shape(
            w,
            o,
            &[
                (-r * 0.12, s * r * 0.68),
                (0., s * r),
                (r * 0.12, s * r * 0.68),
            ],
            ink,
        );
    }
}
pub(crate) fn emblem(size: f32, ink: Hsla, iris: Hsla) -> Div {
    div().flex_none().size(px(size)).child(
        canvas(
            |_, _, _| (),
            move |b, _, w, _| eye(w, b.center(), size * 0.42, ink, iris),
        )
        .size_full(),
    )
}
// Blade capitals, 8 by 12. Separate strokes keep every counter transparent.
fn letter(w: &mut Window, o: Point<Pixels>, ch: char, c: Hsla) {
    let mut path = |v: &[(f32, f32)]| shape(w, o, v, c);
    let stem = &[
        (0., 0.),
        (2.6, 0.),
        (2.2, 1.3),
        (2.2, 10.6),
        (2.9, 12.),
        (0., 12.),
        (0.5, 10.5),
        (0.5, 1.),
    ];
    if matches!(ch, 'E' | 'N' | 'D' | 'P' | 'H' | 'R' | 'M') {
        path(stem);
    }
    match ch {
        'S' => {
            path(&[
                (7.6, 0.),
                (7., 3.),
                (5.9, 1.3),
                (2.1, 1.3),
                (2.1, 4.2),
                (7.5, 6.9),
                (7.5, 10.1),
                (5.5, 12.),
                (0., 12.),
                (0.5, 8.9),
                (1.8, 10.7),
                (5.7, 10.7),
                (5.7, 8.),
                (0.4, 5.4),
                (0.4, 1.9),
                (2.3, 0.),
            ]);
        }
        'E' => {
            path(&[(1., 0.), (7.5, 0.), (7.9, 2.8), (6.1, 1.3), (1., 1.3)]);
            path(&[(1., 5.3), (6., 5.), (5.5, 6.7), (1., 6.5)]);
            path(&[(1., 10.7), (6., 10.7), (8., 9.), (7.4, 12.), (1., 12.)]);
        }
        'N' | 'H' | 'M' => {
            path(&[
                (5.7, 0.),
                (8.4, 0.),
                (7.9, 1.4),
                (7.9, 12.7),
                (6.2, 11.5),
                (6.2, 1.),
            ]);
            match ch {
                'N' => path(&[
                    (1., 0.),
                    (2.4, 0.),
                    (7.3, 9.4),
                    (7.3, 12.),
                    (6., 11.),
                    (1., 2.),
                ]),
                'H' => path(&[(1., 5.5), (7., 5.), (7., 6.6), (1., 6.8)]),
                _ => path(&[
                    (1., 0.),
                    (2.6, 0.),
                    (4.2, 5.1),
                    (6., 0.),
                    (7., 0.),
                    (4.1, 9.),
                ]),
            }
        }
        'D' => {
            path(&[
                (1., 0.),
                (5., 0.),
                (8., 2.8),
                (8., 9.2),
                (5., 12.),
                (1., 12.),
                (1., 10.7),
                (4.4, 10.7),
                (6.1, 9.),
                (6.1, 3.),
                (4.3, 1.3),
                (1., 1.3),
            ]);
        }
        'T' => {
            path(&[
                (-0.3, 0.),
                (8.3, 0.),
                (8.6, 2.8),
                (6.9, 1.3),
                (5., 1.3),
                (5., 10.6),
                (5.6, 12.),
                (2.4, 12.),
                (3., 10.6),
                (3., 1.3),
                (1., 1.3),
                (-0.6, 2.8),
            ]);
        }
        'R' | 'P' => {
            path(&[
                (1., 0.),
                (6., 0.),
                (8., 2.),
                (8., 5.),
                (5.6, 7.),
                (1., 7.),
                (1., 5.7),
                (5., 5.7),
                (6.1, 4.6),
                (6.1, 2.5),
                (5., 1.3),
                (1., 1.3),
            ]);
            if ch == 'R' {
                path(&[(3., 6.), (5., 6.), (8.6, 12.8), (6., 11.8)]);
            }
        }
        'O' => eye(w, o + point(px(4.), px(6.)), 4.7, c, c),
        _ => {}
    }
}
pub(crate) fn title(word: &'static str, c: Hsla) -> Div {
    let width = word.len() as f32 * 10. - 2.;
    div().relative().flex_none().w(px(width)).h(px(14.)).child(
        canvas(
            |_, _, _| (),
            move |b, _, w, _| {
                for (i, ch) in word.chars().enumerate() {
                    letter(w, b.origin + point(px(i as f32 * 10.), px(1.)), ch, c);
                }
            },
        )
        .size_full(),
    )
}
fn accent(f: &Finish) -> Hsla {
    color(if f.tone == Tone::Stop {
        0xff8267
    } else {
        0x37e4ef
    })
}
fn pulse(f: &Finish) -> f32 {
    f.release
        .map_or(0., |t| (t * std::f32::consts::PI).sin().powi(2))
}
pub(crate) fn ink(f: &Finish) -> Hsla {
    match f.tone {
        Tone::Stop => color(0xffdfcb),
        Tone::Disabled if f.release.is_none() => color(0xa0a7ac),
        _ => color(0xfff2cd),
    }
}
pub(crate) fn glow(f: &Finish) -> Vec<BoxShadow> {
    if f.tone == Tone::Disabled && f.release.is_none() {
        return vec![];
    }
    let power = if f.pressed {
        0.1
    } else {
        0.22 + f.charged * 0.32 + pulse(f) * 0.35
    };
    vec![BoxShadow {
        color: accent(f).opacity(power),
        offset: point(px(0.), px(2.)),
        blur_radius: px(12. + f.charged * 7.),
        spread_radius: px(-2.),
    }]
}
pub(crate) fn paint(b: Bounds<Pixels>, f: &Finish, w: &mut Window) {
    let (x, y) = (f32::from(b.size.width), f32::from(b.size.height));
    let o = b.origin;
    let cold = f.tone == Tone::Disabled && f.release.is_none();
    let stop = f.tone == Tone::Stop;
    let a = if cold { color(0x75818a) } else { accent(f) };
    let gold = if cold {
        color(0x59626a)
    } else if stop {
        color(0xc77e64)
    } else {
        color(0xe5bd77)
    };
    let light = if f.pressed {
        0.06
    } else {
        0.24 + 0.34 * f.charged + 0.4 * pulse(f)
    };
    let mut plate = |d: f32, paint: Background| {
        let k = 6. + d * 0.45;
        shape(
            w,
            o,
            &[
                (k, d),
                (x - k, d),
                (x - d, k),
                (x - d, y - k),
                (x - k, y - d),
                (k, y - d),
                (d, y - k),
                (d, k),
            ],
            paint,
        )
    };
    plate(
        0.,
        wash(if f.focused { white() } else { gold }, gold.opacity(0.64)),
    );
    plate(1., wash(color(0x090f19), color(0x111721)));
    plate(2.5, wash(a.opacity(light * 0.78), a.opacity(light * 0.22)));
    plate(
        3.5,
        wash(
            color(if cold {
                0x232932
            } else if stop {
                0x482322
            } else {
                0x103b49
            }),
            color(0x090f19),
        ),
    );
    let mid = x * 0.5;
    shape(
        w,
        o,
        &[
            (4., y * 0.46),
            (x - 4., y * 0.46),
            (x - 4., y - 7.),
            (x - 7., y - 3.5),
            (7., y - 3.5),
            (4., y - 7.),
        ],
        wash(
            a.opacity(0.),
            a.opacity(if cold { 0.06 } else { light * 0.64 }),
        ),
    );
    for s in [-1., 1.] {
        let edge = mid + s * (mid - 3.);
        shape(
            w,
            o,
            &[
                (edge, y * 0.5 - 6.),
                (edge - s * 3., y * 0.5),
                (edge, y * 0.5 + 6.),
                (edge + s * 2., y * 0.5),
            ],
            gold,
        );
    }
    for (yy, sign) in [(0., 1.), (y, -1.)] {
        shape(
            w,
            o,
            &[(mid - 16., yy), (mid + 16., yy), (mid, yy + sign * 2.)],
            gold,
        );
    }
    if !cold {
        spark(w, o + point(px(mid), px(y - 2.)), 2.1 + light, a);
    }
    if let Some(t) = f.release {
        let xx = 6. + (x - 12.) * t;
        let c = o + point(px(xx), px(y / 2.));
        shape(
            w,
            c,
            &[(-12., 11.), (0., -11.), (10., -11.), (-3., 11.)],
            wash(white().opacity(pulse(f) * 0.42), a.opacity(0.)),
        );
        spark(w, o + point(px(xx), px(1.)), pulse(f) * 4., white());
    }
}
