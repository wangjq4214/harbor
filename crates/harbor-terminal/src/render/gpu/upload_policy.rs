use crate::model::DirtyRange;

/// Upload operation selected for a dirty grid.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UploadMode {
    None,
    Incremental,
    Full,
}

/// Pure upload decision, separated from wgpu so it can be tested headlessly.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UploadPlan {
    pub mode: UploadMode,
    pub dirty_range_count: usize,
    pub dirty_cells: usize,
    pub dirty_bytes: usize,
    pub full_bytes: usize,
}

/// Chooses full writes when fragmented or broad damage makes them cheaper.
#[derive(Clone, Copy, Debug)]
pub struct UploadPolicy {
    full_upload_ratio: f64,
    max_incremental_ranges: usize,
}

impl Default for UploadPolicy {
    fn default() -> Self {
        Self {
            full_upload_ratio: 0.5,
            max_incremental_ranges: 64,
        }
    }
}

impl UploadPolicy {
    pub fn decide(
        self,
        rows: usize,
        cols: usize,
        bytes_per_cell: usize,
        dirty_ranges: &[DirtyRange],
        force_full: bool,
    ) -> UploadPlan {
        let dirty_cells = dirty_ranges.iter().fold(0usize, |total, range| {
            total.saturating_add(range.end_col.saturating_sub(range.start_col))
        });
        let dirty_bytes = dirty_cells.saturating_mul(bytes_per_cell);
        let full_bytes = rows.saturating_mul(cols).saturating_mul(bytes_per_cell);
        let mode = if force_full {
            UploadMode::Full
        } else if dirty_ranges.is_empty() {
            UploadMode::None
        } else {
            let ratio = if full_bytes == 0 {
                1.0
            } else {
                dirty_bytes as f64 / full_bytes as f64
            };
            if ratio >= self.full_upload_ratio || dirty_ranges.len() > self.max_incremental_ranges {
                UploadMode::Full
            } else {
                UploadMode::Incremental
            }
        };
        UploadPlan {
            mode,
            dirty_range_count: dirty_ranges.len(),
            dirty_cells,
            dirty_bytes,
            full_bytes,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(row: usize, start_col: usize, end_col: usize) -> DirtyRange {
        DirtyRange {
            row,
            start_col,
            end_col,
        }
    }

    #[test]
    fn should_only_allow_supported_compositing_mode_for_transparency() {
        use wgpu::CompositeAlphaMode::{Auto, Opaque, PostMultiplied, PreMultiplied};
        assert!(super::super::alpha_mode_supports_transparency(
            PreMultiplied
        ));
        assert!(!super::super::alpha_mode_supports_transparency(
            PostMultiplied
        ));
        assert!(!super::super::alpha_mode_supports_transparency(Auto));
        assert!(!super::super::alpha_mode_supports_transparency(Opaque));
        assert!(!super::super::alpha_mode_supports_transparency(
            wgpu::CompositeAlphaMode::Inherit
        ));
    }

    #[test]
    fn upload_policy_selects_none_incremental_and_full_uploads() {
        let policy = UploadPolicy::default();
        assert_eq!(policy.decide(2, 2, 4, &[], false).mode, UploadMode::None);
        assert_eq!(
            policy.decide(10, 10, 4, &[range(2, 1, 2)], false).mode,
            UploadMode::Incremental
        );
        assert_eq!(
            policy
                .decide(
                    10,
                    10,
                    4,
                    &[
                        range(0, 0, 10),
                        range(1, 0, 10),
                        range(2, 0, 10),
                        range(3, 0, 10),
                        range(4, 0, 10)
                    ],
                    false
                )
                .mode,
            UploadMode::Full
        );
    }

    #[test]
    fn upload_policy_uses_full_upload_for_fragmented_or_forced_damage() {
        let policy = UploadPolicy::default();
        let fragmented = (0..65).map(|row| range(row, 0, 1)).collect::<Vec<_>>();
        assert_eq!(
            policy.decide(100, 100, 4, &fragmented, false).mode,
            UploadMode::Full
        );
        assert_eq!(
            policy.decide(2, 2, 8, &[range(1, 1, 2)], true).mode,
            UploadMode::Full
        );
    }

    #[test]
    fn upload_policy_preserves_empty_zero_sized_and_saturated_accounting() {
        let policy = UploadPolicy::default();
        for force_full in [false, true] {
            assert_eq!(
                policy.decide(0, 0, 4, &[], force_full),
                UploadPlan {
                    mode: if force_full {
                        UploadMode::Full
                    } else {
                        UploadMode::None
                    },
                    dirty_range_count: 0,
                    dirty_cells: 0,
                    dirty_bytes: 0,
                    full_bytes: 0,
                }
            );
        }
        assert_eq!(
            policy.decide(0, 0, 4, &[range(0, 0, 0)], false).mode,
            UploadMode::Full
        );
        assert_eq!(
            policy.decide(10, 10, 0, &[range(0, 0, 1)], false).mode,
            UploadMode::Full
        );
        let plan = policy.decide(
            usize::MAX,
            2,
            4,
            &[range(0, 0, usize::MAX), range(1, 0, 2)],
            false,
        );
        assert_eq!(plan.mode, UploadMode::Full);
        assert_eq!(plan.dirty_range_count, 2);
        assert_eq!(plan.dirty_cells, usize::MAX);
        assert_eq!(plan.dirty_bytes, usize::MAX);
        assert_eq!(plan.full_bytes, usize::MAX);
        let ranges = vec![range(0, 0, 1); 64];
        assert_eq!(
            policy.decide(100, 100, 4, &ranges, false).mode,
            UploadMode::Incremental
        );
    }
}
