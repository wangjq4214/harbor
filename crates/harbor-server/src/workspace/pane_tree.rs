//! Pure binary pane split-tree geometry, traversal, and ratio adjustment helpers.

use harbor_ipc::protocol::{
    LogicalSizeDto, PaneDirectionDto, PaneExitStateDto, PaneIdDto, PaneLayoutPresetDto,
    PaneNodeDto, SessionIdDto, SplitAxisDto, SplitBranchDto,
};

#[derive(Clone, Debug, PartialEq)]
pub(super) enum PaneTree {
    Leaf {
        pane_id: PaneIdDto,
        session_id: SessionIdDto,
    },
    Split {
        axis: SplitAxisDto,
        ratio: f32,
        first: Box<PaneTree>,
        second: Box<PaneTree>,
    },
}

impl PaneTree {
    /// Projects this domain tree onto the wire DTO, computing per-leaf remote SSH and exit state.
    pub(super) fn to_dto(
        &self,
        is_remote_ssh: &impl Fn(SessionIdDto) -> bool,
        exit_state: &impl Fn(SessionIdDto) -> Option<PaneExitStateDto>,
    ) -> PaneNodeDto {
        match self {
            Self::Leaf {
                pane_id,
                session_id,
            } => PaneNodeDto::Leaf {
                pane_id: *pane_id,
                session_id: *session_id,
                is_remote_ssh: is_remote_ssh(*session_id),
                exit_state: exit_state(*session_id),
            },
            Self::Split {
                axis,
                ratio,
                first,
                second,
            } => PaneNodeDto::Split {
                axis: *axis,
                ratio: *ratio,
                first: Box::new(first.to_dto(is_remote_ssh, exit_state)),
                second: Box::new(second.to_dto(is_remote_ssh, exit_state)),
            },
        }
    }
}

const DEFAULT_RESIZE_RATIO_STEP: f32 = 0.05;
const MIN_RESIZE_RATIO_STEP: f32 = 0.01;
const MAX_RESIZE_RATIO_STEP: f32 = 0.05;
const TARGET_RESIZE_STEP_DP: f32 = 40.0;
const MAIN_STACK_RATIO: f32 = 0.60;
const MIN_LAYOUT_PRESET_PANES: usize = 2;
const MAX_LAYOUT_PRESET_PANES: usize = 6;

#[derive(Clone, Copy, Debug)]
struct NormRect {
    min_x: f32,
    min_y: f32,
    max_x: f32,
    max_y: f32,
}

fn clamp_ratio(ratio: f32) -> f32 {
    if ratio.is_finite() {
        ratio.clamp(
            harbor_config::SPLIT_RATIO_MIN,
            harbor_config::SPLIT_RATIO_MAX,
        )
    } else {
        0.5
    }
}

fn node_at_path_mut<'a>(
    mut cursor: &'a mut PaneTree,
    path: &[SplitBranchDto],
) -> Option<&'a mut PaneTree> {
    for branch in path {
        cursor = match cursor {
            PaneTree::Split { first, second, .. } => match branch {
                SplitBranchDto::First => first,
                SplitBranchDto::Second => second,
            },
            PaneTree::Leaf { .. } => return None,
        };
    }
    Some(cursor)
}

pub(super) fn collect_preorder(node: &PaneTree, out: &mut Vec<(PaneIdDto, SessionIdDto)>) {
    match node {
        PaneTree::Leaf {
            pane_id,
            session_id,
        } => out.push((*pane_id, *session_id)),
        PaneTree::Split { first, second, .. } => {
            collect_preorder(first, out);
            collect_preorder(second, out);
        }
    }
}

pub(super) fn collect_preorder_sessions(node: &PaneTree, out: &mut Vec<SessionIdDto>) {
    match node {
        PaneTree::Leaf { session_id, .. } => out.push(*session_id),
        PaneTree::Split { first, second, .. } => {
            collect_preorder_sessions(first, out);
            collect_preorder_sessions(second, out);
        }
    }
}

pub(super) fn split_tree(
    node: &mut PaneTree,
    source: PaneIdDto,
    target: PaneIdDto,
    target_session: SessionIdDto,
    axis: SplitAxisDto,
) -> bool {
    match node {
        PaneTree::Leaf { pane_id, .. } if *pane_id == source => {
            let first = Box::new(node.clone());
            let second = Box::new(PaneTree::Leaf {
                pane_id: target,
                session_id: target_session,
            });
            *node = PaneTree::Split {
                axis,
                ratio: 0.5,
                first,
                second,
            };
            true
        }
        PaneTree::Leaf { .. } => false,
        PaneTree::Split { first, second, .. } => {
            split_tree(first, source, target, target_session, axis)
                || split_tree(second, source, target, target_session, axis)
        }
    }
}

/// Replaces the backing session of `target_pane` in place, returning the previous session ID.
pub(super) fn replace_session(
    node: &mut PaneTree,
    target_pane: PaneIdDto,
    new_session: SessionIdDto,
) -> Option<SessionIdDto> {
    match node {
        PaneTree::Leaf {
            pane_id,
            session_id,
        } if *pane_id == target_pane => {
            let old = *session_id;
            *session_id = new_session;
            Some(old)
        }
        PaneTree::Leaf { .. } => None,
        PaneTree::Split { first, second, .. } => replace_session(first, target_pane, new_session)
            .or_else(|| replace_session(second, target_pane, new_session)),
    }
}

/// Swaps two leaf panes in-place, preserving the split tree structure and ratios.
pub(super) fn swap_leaves(node: &mut PaneTree, a: PaneIdDto, b: PaneIdDto) -> bool {
    if a == b {
        return false;
    }
    fn find_session(node: &PaneTree, target: PaneIdDto) -> Option<SessionIdDto> {
        match node {
            PaneTree::Leaf {
                pane_id,
                session_id,
            } => (*pane_id == target).then_some(*session_id),
            PaneTree::Split { first, second, .. } => {
                find_session(first, target).or_else(|| find_session(second, target))
            }
        }
    }
    fn rewrite(
        node: &mut PaneTree,
        a: PaneIdDto,
        sa: SessionIdDto,
        b: PaneIdDto,
        sb: SessionIdDto,
    ) {
        match node {
            PaneTree::Leaf {
                pane_id,
                session_id,
            } => {
                if *pane_id == a {
                    *pane_id = b;
                    *session_id = sb;
                } else if *pane_id == b {
                    *pane_id = a;
                    *session_id = sa;
                }
            }
            PaneTree::Split { first, second, .. } => {
                rewrite(first, a, sa, b, sb);
                rewrite(second, a, sa, b, sb);
            }
        }
    }
    let (Some(sa), Some(sb)) = (find_session(node, a), find_session(node, b)) else {
        return false;
    };
    rewrite(node, a, sa, b, sb);
    true
}

/// Detaches `source` from `tree` and inserts it as a split on `side` of `target`.
pub(super) fn dock_pane(
    tree: PaneTree,
    source: PaneIdDto,
    source_session: SessionIdDto,
    target: PaneIdDto,
    side: PaneDirectionDto,
) -> Option<PaneTree> {
    if source == target {
        return None;
    }
    let mut reduced = remove_from_tree(tree, source)?;
    let (axis, source_first) = match side {
        PaneDirectionDto::Left => (SplitAxisDto::Horizontal, true),
        PaneDirectionDto::Right => (SplitAxisDto::Horizontal, false),
        PaneDirectionDto::Up => (SplitAxisDto::Vertical, true),
        PaneDirectionDto::Down => (SplitAxisDto::Vertical, false),
    };
    fn insert_on_side(
        node: &mut PaneTree,
        source: PaneIdDto,
        source_session: SessionIdDto,
        target: PaneIdDto,
        axis: SplitAxisDto,
        source_first: bool,
    ) -> bool {
        match node {
            PaneTree::Leaf { pane_id, .. } if *pane_id == target => {
                let target_leaf = Box::new(node.clone());
                let source_leaf = Box::new(PaneTree::Leaf {
                    pane_id: source,
                    session_id: source_session,
                });
                let (first, second) = if source_first {
                    (source_leaf, target_leaf)
                } else {
                    (target_leaf, source_leaf)
                };
                *node = PaneTree::Split {
                    axis,
                    ratio: 0.5,
                    first,
                    second,
                };
                true
            }
            PaneTree::Leaf { .. } => false,
            PaneTree::Split { first, second, .. } => {
                insert_on_side(first, source, source_session, target, axis, source_first)
                    || insert_on_side(second, source, source_session, target, axis, source_first)
            }
        }
    }
    insert_on_side(
        &mut reduced,
        source,
        source_session,
        target,
        axis,
        source_first,
    )
    .then_some(reduced)
}

pub(super) fn remove_from_tree(node: PaneTree, target: PaneIdDto) -> Option<PaneTree> {
    match node {
        PaneTree::Leaf { pane_id, .. } => (pane_id != target).then_some(node),
        PaneTree::Split {
            axis,
            ratio,
            first,
            second,
        } => match (
            remove_from_tree(*first, target),
            remove_from_tree(*second, target),
        ) {
            (Some(first), Some(second)) => Some(PaneTree::Split {
                axis,
                ratio,
                first: Box::new(first),
                second: Box::new(second),
            }),
            (first, second) => first.or(second),
        },
    }
}

fn collect_pane_rects(node: &PaneTree, rect: NormRect, out: &mut Vec<(PaneIdDto, NormRect)>) {
    match node {
        PaneTree::Leaf { pane_id, .. } => out.push((*pane_id, rect)),
        PaneTree::Split {
            axis,
            ratio,
            first,
            second,
        } => {
            let r = clamp_ratio(*ratio);
            match axis {
                SplitAxisDto::Horizontal => {
                    let split_x = rect.min_x + (rect.max_x - rect.min_x) * r;
                    collect_pane_rects(
                        first,
                        NormRect {
                            max_x: split_x,
                            ..rect
                        },
                        out,
                    );
                    collect_pane_rects(
                        second,
                        NormRect {
                            min_x: split_x,
                            ..rect
                        },
                        out,
                    );
                }
                SplitAxisDto::Vertical => {
                    let split_y = rect.min_y + (rect.max_y - rect.min_y) * r;
                    collect_pane_rects(
                        first,
                        NormRect {
                            max_y: split_y,
                            ..rect
                        },
                        out,
                    );
                    collect_pane_rects(
                        second,
                        NormRect {
                            min_y: split_y,
                            ..rect
                        },
                        out,
                    );
                }
            }
        }
    }
}

fn directional_metrics(
    current: NormRect,
    rect: NormRect,
    dir: PaneDirectionDto,
    eps: f32,
) -> Option<(f32, f32, f32)> {
    let (cur_lo, cur_hi, rect_lo, rect_hi, cur_o_lo, cur_o_hi, rect_o_lo, rect_o_hi, positive) =
        match dir {
            PaneDirectionDto::Left => (
                current.min_x,
                current.max_x,
                rect.min_x,
                rect.max_x,
                current.min_y,
                current.max_y,
                rect.min_y,
                rect.max_y,
                false,
            ),
            PaneDirectionDto::Right => (
                current.min_x,
                current.max_x,
                rect.min_x,
                rect.max_x,
                current.min_y,
                current.max_y,
                rect.min_y,
                rect.max_y,
                true,
            ),
            PaneDirectionDto::Up => (
                current.min_y,
                current.max_y,
                rect.min_y,
                rect.max_y,
                current.min_x,
                current.max_x,
                rect.min_x,
                rect.max_x,
                false,
            ),
            PaneDirectionDto::Down => (
                current.min_y,
                current.max_y,
                rect.min_y,
                rect.max_y,
                current.min_x,
                current.max_x,
                rect.min_x,
                rect.max_x,
                true,
            ),
        };
    let edge_dist = if positive {
        if rect_lo < cur_hi - eps {
            return None;
        }
        (rect_lo - cur_hi).max(0.0)
    } else {
        if rect_hi > cur_lo + eps {
            return None;
        }
        (cur_lo - rect_hi).max(0.0)
    };
    let overlap = rect_o_hi.min(cur_o_hi) - rect_o_lo.max(cur_o_lo);
    let cur_center = (cur_o_lo + cur_o_hi) * 0.5;
    let cand_center = (rect_o_lo + rect_o_hi) * 0.5;
    Some((edge_dist, overlap, (cand_center - cur_center).abs()))
}

pub(super) fn select_directional_pane(
    tree: &PaneTree,
    focused: PaneIdDto,
    dir: PaneDirectionDto,
) -> Option<PaneIdDto> {
    const EPS: f32 = 1e-4;
    let mut rects = Vec::new();
    collect_pane_rects(
        tree,
        NormRect {
            min_x: 0.0,
            min_y: 0.0,
            max_x: 1.0,
            max_y: 1.0,
        },
        &mut rects,
    );
    let current = rects.iter().find(|(id, _)| *id == focused)?.1;

    struct Candidate {
        id: PaneIdDto,
        dist_bucket: i64,
        overlap: f32,
        edge_dist: f32,
        center_delta: f32,
    }

    let mut best: Option<Candidate> = None;
    for (id, rect) in rects {
        if id == focused {
            continue;
        }
        let Some((edge_dist, overlap, center_delta)) = directional_metrics(current, rect, dir, EPS)
        else {
            continue;
        };
        if overlap <= EPS {
            continue;
        }
        let cand = Candidate {
            id,
            dist_bucket: (edge_dist / EPS).round() as i64,
            overlap,
            edge_dist,
            center_delta,
        };
        let is_better = match &best {
            None => true,
            Some(prev) => {
                if cand.dist_bucket != prev.dist_bucket {
                    cand.dist_bucket < prev.dist_bucket
                } else if (cand.overlap - prev.overlap).abs() > EPS {
                    cand.overlap > prev.overlap
                } else if (cand.edge_dist - prev.edge_dist).abs() > EPS {
                    cand.edge_dist < prev.edge_dist
                } else if (cand.center_delta - prev.center_delta).abs() > EPS {
                    cand.center_delta < prev.center_delta
                } else {
                    cand.id.0 < prev.id.0
                }
            }
        };
        if is_better {
            best = Some(cand);
        }
    }
    best.map(|c| c.id)
}

fn adaptive_resize_ratio_step(
    root: &PaneTree,
    path_to_target: &[SplitBranchDto],
    required_axis: SplitAxisDto,
    viewport_size: Option<LogicalSizeDto>,
) -> f32 {
    let Some(viewport) = viewport_size else {
        return DEFAULT_RESIZE_RATIO_STEP;
    };
    let mut extent = match required_axis {
        SplitAxisDto::Horizontal => viewport.width,
        SplitAxisDto::Vertical => viewport.height,
    };
    if !extent.is_finite() || extent <= 0.0 {
        return DEFAULT_RESIZE_RATIO_STEP;
    }

    let mut cursor = root;
    for branch in path_to_target {
        let PaneTree::Split {
            axis,
            ratio,
            first,
            second,
        } = cursor
        else {
            break;
        };
        if *axis == required_axis {
            let clamped = clamp_ratio(*ratio);
            extent *= match branch {
                SplitBranchDto::First => clamped,
                SplitBranchDto::Second => 1.0 - clamped,
            };
        }
        cursor = match branch {
            SplitBranchDto::First => first,
            SplitBranchDto::Second => second,
        };
    }

    if !extent.is_finite() || extent <= 0.0 {
        DEFAULT_RESIZE_RATIO_STEP
    } else {
        (TARGET_RESIZE_STEP_DP / extent).clamp(MIN_RESIZE_RATIO_STEP, MAX_RESIZE_RATIO_STEP)
    }
}

pub(super) fn resize_split_direction(
    node: &mut PaneTree,
    focused: PaneIdDto,
    dir: PaneDirectionDto,
    viewport_size: Option<LogicalSizeDto>,
) -> bool {
    let required_axis = match dir {
        PaneDirectionDto::Left | PaneDirectionDto::Right => SplitAxisDto::Horizontal,
        PaneDirectionDto::Up | PaneDirectionDto::Down => SplitAxisDto::Vertical,
    };

    fn find_path(node: &PaneTree, target: PaneIdDto, path: &mut Vec<SplitBranchDto>) -> bool {
        match node {
            PaneTree::Leaf { pane_id, .. } => *pane_id == target,
            PaneTree::Split { first, second, .. } => {
                path.push(SplitBranchDto::First);
                if find_path(first, target, path) {
                    return true;
                }
                path.pop();
                path.push(SplitBranchDto::Second);
                if find_path(second, target, path) {
                    return true;
                }
                path.pop();
                false
            }
        }
    }

    let mut path = Vec::new();
    if !find_path(node, focused, &mut path) {
        return false;
    }

    let mut deepest_match = None;
    let mut cursor: &PaneTree = node;
    for (depth, branch) in path.iter().enumerate() {
        let PaneTree::Split {
            axis,
            first,
            second,
            ..
        } = cursor
        else {
            break;
        };
        if *axis == required_axis {
            deepest_match = Some(depth);
        }
        cursor = match branch {
            SplitBranchDto::First => first,
            SplitBranchDto::Second => second,
        };
    }

    let Some(target_depth) = deepest_match else {
        return false;
    };
    let step =
        adaptive_resize_ratio_step(node, &path[..target_depth], required_axis, viewport_size);
    let delta = match dir {
        PaneDirectionDto::Left | PaneDirectionDto::Up => -step,
        PaneDirectionDto::Right | PaneDirectionDto::Down => step,
    };
    let Some(PaneTree::Split { ratio, .. }) = node_at_path_mut(node, &path[..target_depth]) else {
        return false;
    };
    let next = clamp_ratio(clamp_ratio(*ratio) + delta);
    if (next - *ratio).abs() > 1e-5 {
        *ratio = next;
        return true;
    }
    false
}

pub(super) fn set_split_ratio(node: &mut PaneTree, path: &[SplitBranchDto], ratio: f32) -> bool {
    if !ratio.is_finite() {
        return false;
    }
    let Some(PaneTree::Split { ratio: current, .. }) = node_at_path_mut(node, path) else {
        return false;
    };
    let clamped = clamp_ratio(ratio);
    if (clamped - *current).abs() > 1e-5 {
        *current = clamped;
        return true;
    }
    false
}

fn collect_leaves(node: &PaneTree, out: &mut Vec<PaneTree>) {
    match node {
        PaneTree::Leaf { .. } => out.push(node.clone()),
        PaneTree::Split { first, second, .. } => {
            collect_leaves(first, out);
            collect_leaves(second, out);
        }
    }
}

fn axis_span(node: &PaneTree, axis: SplitAxisDto) -> usize {
    match node {
        PaneTree::Leaf { .. } => 1,
        PaneTree::Split {
            axis: split_axis,
            first,
            second,
            ..
        } => {
            if *split_axis == axis {
                axis_span(first, axis) + axis_span(second, axis)
            } else {
                axis_span(first, axis).max(axis_span(second, axis))
            }
        }
    }
}

fn equalize_tree(node: &PaneTree) -> PaneTree {
    match node {
        PaneTree::Leaf { .. } => node.clone(),
        PaneTree::Split {
            axis,
            first,
            second,
            ..
        } => {
            let left_span = axis_span(first, *axis) as f32;
            let right_span = axis_span(second, *axis) as f32;
            let ratio = clamp_ratio(left_span / (left_span + right_span));
            PaneTree::Split {
                axis: *axis,
                ratio,
                first: Box::new(equalize_tree(first)),
                second: Box::new(equalize_tree(second)),
            }
        }
    }
}

fn build_chain(leaves: &[PaneTree], axis: SplitAxisDto) -> PaneTree {
    debug_assert!(!leaves.is_empty());
    if leaves.len() == 1 {
        return leaves[0].clone();
    }
    let ratio = clamp_ratio(1.0 / leaves.len() as f32);
    PaneTree::Split {
        axis,
        ratio,
        first: Box::new(leaves[0].clone()),
        second: Box::new(build_chain(&leaves[1..], axis)),
    }
}

pub(super) fn preset_supports_pane_count(preset: PaneLayoutPresetDto, pane_count: usize) -> bool {
    if !(MIN_LAYOUT_PRESET_PANES..=MAX_LAYOUT_PRESET_PANES).contains(&pane_count) {
        return false;
    }
    match preset {
        PaneLayoutPresetDto::Equalize
        | PaneLayoutPresetDto::Columns
        | PaneLayoutPresetDto::Rows => true,
        PaneLayoutPresetDto::MainStack => pane_count >= 3,
        PaneLayoutPresetDto::Grid => pane_count >= 4,
    }
}

/// Applies a quick layout preset to a `2..=6` pane split tree, preserving live leaf identity.
pub(super) fn apply_layout_preset(
    tree: &PaneTree,
    preset: PaneLayoutPresetDto,
    focused_pane: PaneIdDto,
    anchor_pane: Option<PaneIdDto>,
) -> Option<PaneTree> {
    let mut leaves = Vec::new();
    collect_leaves(tree, &mut leaves);
    if !preset_supports_pane_count(preset, leaves.len()) {
        return None;
    }
    match preset {
        PaneLayoutPresetDto::Equalize => Some(equalize_tree(tree)),
        PaneLayoutPresetDto::Columns => Some(build_chain(&leaves, SplitAxisDto::Horizontal)),
        PaneLayoutPresetDto::Rows => Some(build_chain(&leaves, SplitAxisDto::Vertical)),
        PaneLayoutPresetDto::Grid => {
            let top_count = leaves.len().div_ceil(2);
            Some(PaneTree::Split {
                axis: SplitAxisDto::Vertical,
                ratio: 0.5,
                first: Box::new(build_chain(&leaves[..top_count], SplitAxisDto::Horizontal)),
                second: Box::new(build_chain(&leaves[top_count..], SplitAxisDto::Horizontal)),
            })
        }
        PaneLayoutPresetDto::MainStack => {
            let find_leaf = |target: PaneIdDto| {
                leaves.iter().position(
                    |node| matches!(node, PaneTree::Leaf { pane_id, .. } if *pane_id == target),
                )
            };
            let main_idx = anchor_pane
                .and_then(find_leaf)
                .or_else(|| find_leaf(focused_pane))
                .unwrap_or(0);
            let main_leaf = leaves.remove(main_idx);
            Some(PaneTree::Split {
                axis: SplitAxisDto::Horizontal,
                ratio: clamp_ratio(MAIN_STACK_RATIO),
                first: Box::new(main_leaf),
                second: Box::new(build_chain(&leaves, SplitAxisDto::Vertical)),
            })
        }
    }
}
