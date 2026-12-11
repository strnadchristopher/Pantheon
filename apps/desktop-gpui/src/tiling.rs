//! Native port of the fork's MIT-licensed features/tiling/engine.ts geometry
//! (adapted from Tiled Sessions 0.7.0, Christopher Strnad).
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    #[default]
    Grid,
    Master,
    Dwindle,
    Columns,
}

impl Layout {
    pub const ALL: [Self; 4] = [Self::Grid, Self::Master, Self::Dwindle, Self::Columns];
    pub fn label(self) -> &'static str {
        match self {
            Self::Grid => "grid",
            Self::Master => "master",
            Self::Dwindle => "dwindle",
            Self::Columns => "columns",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Row,
    Column,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Tile(u64),
    Split {
        axis: Axis,
        weights: Vec<f32>,
        children: Vec<Node>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub area: Area,
}

fn split(axis: Axis, mut children: Vec<Node>, weights: Vec<f32>) -> Node {
    if children.len() == 1 {
        return children.remove(0);
    }
    let weights = if weights.is_empty() {
        vec![1.; children.len()]
    } else {
        weights
    };
    Node::Split {
        axis,
        weights,
        children,
    }
}

fn grid_columns(count: usize, area: Area) -> usize {
    let mut best = (1, f32::INFINITY);
    for cols in 1..=count {
        let rows = count.div_ceil(cols);
        let cost = (area.width / cols as f32 / (area.height / rows as f32))
            .ln()
            .abs()
            + 0.35 * (rows * cols - count) as f32;
        if cost < best.1 - 1e-9 {
            best = (cols, cost);
        }
    }
    best.0
}

fn grid(ids: &[u64], columns: usize) -> Node {
    split(
        Axis::Column,
        ids.chunks(columns)
            .map(|row| {
                split(
                    Axis::Row,
                    row.iter().copied().map(Node::Tile).collect(),
                    vec![],
                )
            })
            .collect(),
        vec![],
    )
}

fn dwindle(ids: &[u64], area: Area) -> Node {
    let [first, rest @ ..] = ids else {
        unreachable!("non-empty tiling")
    };
    if rest.is_empty() {
        return Node::Tile(*first);
    }
    let (axis, mut next) = (
        if area.width >= area.height {
            Axis::Row
        } else {
            Axis::Column
        },
        area,
    );
    match axis {
        Axis::Row => next.width *= 0.5,
        Axis::Column => next.height *= 0.5,
    }
    split(axis, vec![Node::Tile(*first), dwindle(rest, next)], vec![])
}

fn canonical(layout: Layout, ids: &[u64], area: Area, ratio: f32) -> Node {
    if ids.len() == 1 {
        return Node::Tile(ids[0]);
    }
    match layout {
        Layout::Grid => grid(ids, grid_columns(ids.len(), area)),
        Layout::Columns => split(
            Axis::Row,
            ids.iter().copied().map(Node::Tile).collect(),
            vec![],
        ),
        Layout::Master => split(
            Axis::Row,
            vec![Node::Tile(ids[0]), grid(&ids[1..], 1)],
            vec![ratio, 1. - ratio],
        ),
        Layout::Dwindle => dwindle(ids, area),
    }
}

fn transpose(node: Node) -> Node {
    match node {
        Node::Tile(_) => node,
        Node::Split {
            axis,
            weights,
            children,
        } => Node::Split {
            axis: match axis {
                Axis::Row => Axis::Column,
                Axis::Column => Axis::Row,
            },
            weights,
            children: children.into_iter().map(transpose).collect(),
        },
    }
}

impl Node {
    pub fn rects(&self, rect: Rect, out: &mut Vec<(u64, Rect)>) {
        match self {
            Self::Tile(id) => out.push((*id, rect)),
            Self::Split {
                axis,
                weights,
                children,
            } => {
                let total: f32 = weights.iter().sum();
                let mut offset = 0.;
                for (child, weight) in children.iter().zip(weights) {
                    let share = weight / total;
                    let mut bounds = rect;
                    match axis {
                        Axis::Row => {
                            bounds.x += offset * rect.area.width;
                            bounds.area.width *= share;
                        }
                        Axis::Column => {
                            bounds.y += offset * rect.area.height;
                            bounds.area.height *= share;
                        }
                    }
                    child.rects(bounds, out);
                    offset += share;
                }
            }
        }
    }
}

fn shortfall(node: &Node, area: Area) -> (f32, f32) {
    let mut rects = Vec::new();
    node.rects(Rect { x: 0., y: 0., area }, &mut rects);
    rects.into_iter().fold((0_f32, 0_f32), |(w, h), (_, rect)| {
        (
            w.max(320. - rect.area.width),
            h.max(160. - rect.area.height),
        )
    })
}

fn fitting_columns(area: Area, count: usize) -> usize {
    ((area.width / 320.) as usize).clamp(1, count)
}

pub fn portrait(previous: bool, area: Area) -> bool {
    area.width > 0.
        && area.height > 0.
        && if previous {
            area.width / area.height <= 1.1
        } else {
            area.width / area.height < 0.9
        }
}

pub fn arrangement(
    layout: Layout,
    ids: &[u64],
    area: Area,
    portrait: bool,
    flipped: bool,
    ratio: f32,
) -> Node {
    let ratio = (ratio.clamp(0.15, 0.85) * 100.).round() / 100.;
    let landscape = Area {
        width: area.width.max(area.height),
        height: area.width.min(area.height),
    };
    let wanted = canonical(layout, ids, landscape, ratio);
    let turned = portrait != flipped;
    let wanted = if turned { transpose(wanted) } else { wanted };
    let mut candidates = Vec::new();
    if layout == Layout::Master && ids.len() > 2 {
        let mut rest = area;
        let axis = if turned {
            rest.height *= 1. - ratio;
            Axis::Column
        } else {
            rest.width *= 1. - ratio;
            Axis::Row
        };
        candidates.push(split(
            axis,
            vec![
                Node::Tile(ids[0]),
                arrangement(Layout::Grid, &ids[1..], rest, false, false, ratio),
            ],
            vec![ratio, 1. - ratio],
        ));
    }
    candidates.push(grid(ids, fitting_columns(area, ids.len())));
    candidates.push(grid(ids, grid_columns(ids.len(), area)));
    candidates.into_iter().fold(wanted, |best, candidate| {
        let (a, b) = (shortfall(&candidate, area), shortfall(&best, area));
        if a.0 < b.0 - 0.5 || ((a.0 - b.0).abs() < 0.5 && a.1 < b.1 - 0.5) {
            candidate
        } else {
            best
        }
    })
}

pub fn fullscreen(ids: &[u64], focused: u64, area: Area) -> Node {
    let rest: Vec<_> = ids.iter().copied().filter(|id| *id != focused).collect();
    if rest.is_empty() {
        return Node::Tile(focused);
    }
    let cols = fitting_columns(area, rest.len());
    let strip = (area.height * 0.4).min(36. * rest.len().div_ceil(cols) as f32);
    split(
        Axis::Column,
        vec![Node::Tile(focused), grid(&rest, cols)],
        vec![area.height - strip, strip],
    )
}

#[derive(Clone, Copy)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

pub fn neighbor(rects: &[(u64, Rect)], active: u64, direction: Direction) -> Option<u64> {
    let (_, from) = rects.iter().find(|(id, _)| *id == active)?;
    let horizontal = matches!(direction, Direction::Left | Direction::Right);
    let (right, bottom) = (from.x + from.area.width, from.y + from.area.height);
    rects
        .iter()
        .filter(|(id, _)| *id != active)
        .filter_map(|(id, to)| {
            let (to_right, to_bottom) = (to.x + to.area.width, to.y + to.area.height);
            let overlap = if horizontal {
                bottom.min(to_bottom) - from.y.max(to.y)
            } else {
                right.min(to_right) - from.x.max(to.x)
            };
            let gap = match direction {
                Direction::Left => from.x - to_right,
                Direction::Right => to.x - right,
                Direction::Up => from.y - to_bottom,
                Direction::Down => to.y - bottom,
            };
            (gap >= -0.5 && overlap > 0.5).then_some((*id, gap.max(0.), overlap))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1).then_with(|| b.2.total_cmp(&a.2)))
        .map(|(id, _, _)| id)
}

/// The chat Ctrl+Alt+Arrow moves to: the tile beside `active` in that
/// direction; with none there, Left and Right step to the previous or next
/// chat in tile `order` (wrapping), so the keys still move between chats
/// when the active tile sits at an edge.
pub fn step(
    rects: &[(u64, Rect)],
    order: &[u64],
    active: u64,
    direction: Direction,
) -> Option<u64> {
    neighbor(rects, active, direction).or_else(|| {
        let forward = match direction {
            Direction::Left => false,
            Direction::Right => true,
            Direction::Up | Direction::Down => return None,
        };
        let index = order.iter().position(|id| *id == active)?;
        let count = order.len();
        (count > 1).then(|| order[(index + if forward { 1 } else { count - 1 }) % count])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rects(node: Node, area: Area) -> Vec<Rect> {
        let mut out = vec![];
        node.rects(Rect { x: 0., y: 0., area }, &mut out);
        out.into_iter().map(|(_, rect)| rect).collect()
    }

    #[test]
    fn orientations_switch_with_hysteresis_and_keep_width_floor() {
        let landscape = Area {
            width: 1080.,
            height: 720.,
        };
        let tall = Area {
            width: 500.,
            height: 1000.,
        };
        let square = Area {
            width: 700.,
            height: 700.,
        };
        assert!(!portrait(false, square));
        assert!(portrait(true, square));
        let columns = rects(
            arrangement(Layout::Columns, &[1, 2, 3], landscape, false, false, 0.55),
            landscape,
        );
        assert!(columns.iter().all(|r| r.y == 0. && r.area.width >= 320.));
        let stack = rects(
            arrangement(Layout::Columns, &[1, 2, 3], tall, true, false, 0.55),
            tall,
        );
        assert!(
            stack
                .iter()
                .all(|r| r.x == 0. && r.area.width == tall.width)
        );
        assert!(
            stack
                .windows(2)
                .all(|p| p[1].y >= p[0].y + p[0].area.height - 0.01)
        );
    }

    #[test]
    fn directional_navigation_uses_shared_edges_after_flipping() {
        let area = Area {
            width: 1012.,
            height: 672.,
        };
        let mut tiles = Vec::new();
        arrangement(Layout::Master, &[1, 2, 3], area, false, true, 0.55)
            .rects(Rect { x: 0., y: 0., area }, &mut tiles);
        assert_eq!(neighbor(&tiles, 1, Direction::Down), Some(2));
        assert_eq!(neighbor(&tiles, 2, Direction::Right), Some(3));
        assert_eq!(neighbor(&tiles, 3, Direction::Up), Some(1));
        assert_eq!(neighbor(&tiles, 3, Direction::Down), None);
    }

    #[test]
    fn ctrl_alt_arrows_step_between_chats_past_the_edges() {
        let area = Area {
            width: 1200.,
            height: 700.,
        };
        let order = [7, 8, 9];
        let mut tiles = Vec::new();
        arrangement(Layout::Columns, &order, area, false, false, 0.55)
            .rects(Rect { x: 0., y: 0., area }, &mut tiles);
        assert_eq!(step(&tiles, &order, 7, Direction::Right), Some(8));
        assert_eq!(step(&tiles, &order, 8, Direction::Right), Some(9));
        assert_eq!(step(&tiles, &order, 9, Direction::Left), Some(8));
        // At an edge Left and Right wrap through the chats in tile order.
        assert_eq!(step(&tiles, &order, 9, Direction::Right), Some(7));
        assert_eq!(step(&tiles, &order, 7, Direction::Left), Some(9));
        // Up and Down stay spatial: nothing above or below a column.
        assert_eq!(step(&tiles, &order, 8, Direction::Up), None);
        assert_eq!(step(&tiles, &order, 8, Direction::Down), None);
        // A lone chat has nowhere to go.
        let mut lone = Vec::new();
        arrangement(Layout::Columns, &[7], area, false, false, 0.55)
            .rects(Rect { x: 0., y: 0., area }, &mut lone);
        assert_eq!(step(&lone, &[7], 7, Direction::Right), None);
        // A grid moves spatially in all four directions.
        let order = [1, 2, 3, 4];
        let mut grid = Vec::new();
        arrangement(Layout::Grid, &order, area, false, false, 0.55)
            .rects(Rect { x: 0., y: 0., area }, &mut grid);
        let below = step(&grid, &order, 1, Direction::Down).expect("tile below");
        assert_eq!(step(&grid, &order, below, Direction::Up), Some(1));
        let beside = step(&grid, &order, 1, Direction::Right).expect("tile beside");
        assert_ne!(beside, below);
    }

    #[test]
    fn fullscreen_leaves_a_real_header_strip() {
        let area = Area {
            width: 860.,
            height: 720.,
        };
        let layout = rects(fullscreen(&[1, 2, 3], 2, area), area);
        assert_eq!(layout[0].area.height, 684.);
        assert!(layout[1..].iter().all(|r| r.area.height == 36.));
    }
}
