//! Sparse colored geometry retained by row and coalesced into one GPU buffer,
//! used only by boxes and decorations. Empty layers hold zero GPU allocation
//! (`M = 0`); empty rows hold zero CPU vertex allocation.
use super::{ColoredVertex, PackedColoredVertex, TerminalGpuAccess, create_sized_vertex_buffer};
use crate::snapshot::DirtyRange;

#[derive(Default)]
struct Row {
    vertices: Vec<PackedColoredVertex>,
    offset: usize,
    changed: bool,
}

#[derive(Default)]
pub(crate) struct ColoredRows {
    rows: Vec<Row>,
    gpu_buffer: Option<wgpu::Buffer>,
    gpu_capacity: usize,
    total_vertices: u32,
    staging: Vec<PackedColoredVertex>,
}

impl ColoredRows {
    /// Call only after validating the grid, ranges and projection. Global
    /// invalidation rebuilds all rows; ordinary damage rebuilds touched rows.
    pub(crate) fn prepare(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        row_count: usize,
        ranges: &[DirtyRange],
        full: bool,
        mut build: impl FnMut(usize, &mut Vec<PackedColoredVertex>),
    ) {
        if !full && ranges.is_empty() {
            return;
        }
        let (_, old_gpu, old_cpu) = self.vertex_storage();
        self.rows.resize_with(row_count, Row::default);
        // Descriptor capacity is not vertex staging, but don't retain its peak either.
        if self.rows.capacity() > row_count.saturating_mul(4) {
            self.rows = std::mem::take(&mut self.rows).into_boxed_slice().into_vec();
        }
        for row in &mut self.rows {
            row.changed = full;
        }
        if !full {
            for range in ranges.iter().filter(|r| r.start_col < r.end_col) {
                self.rows[range.row].changed = true;
            }
        }
        let mut any_len_changed = false;
        let mut any_changed = false;
        for (index, row) in self.rows.iter_mut().enumerate() {
            if row.changed {
                let prev_len = row.vertices.len();
                row.vertices.clear();
                build(index, &mut row.vertices);
                any_changed = true;
                if row.vertices.len() != prev_len {
                    any_len_changed = true;
                }
            }
        }

        let (demand, _, cpu_capacity) = self.vertex_storage();
        if demand == 0 {
            for row in &mut self.rows {
                *row = Row::default();
            }
            self.gpu_buffer = None;
            self.gpu_capacity = 0;
            self.total_vertices = 0;
            self.staging = Vec::new();
            return;
        }

        let max_vertices = (gpu.device().limits().max_buffer_size
            / std::mem::size_of::<PackedColoredVertex>() as u64)
            as usize;
        let projected_gpu = if demand > self.gpu_capacity {
            demand.saturating_mul(2).min(max_vertices)
        } else {
            self.gpu_capacity
        };
        let trim_gpu = old_gpu.max(projected_gpu) > demand.saturating_mul(4);
        let trim_cpu = old_cpu.max(cpu_capacity) > demand.saturating_mul(4);

        let mut next_offset = 0usize;
        let mut first_shifted_row: Option<usize> = None;
        for (index, row) in self.rows.iter_mut().enumerate() {
            let count = row.vertices.len();
            if count == 0 {
                if row.offset != next_offset && first_shifted_row.is_none() {
                    first_shifted_row = Some(index);
                }
                *row = Row::default();
                row.offset = next_offset;
                continue;
            }
            if trim_cpu && row.vertices.capacity() > count.saturating_mul(2) {
                row.vertices = std::mem::take(&mut row.vertices)
                    .into_boxed_slice()
                    .into_vec();
            }
            if row.offset != next_offset && first_shifted_row.is_none() {
                first_shifted_row = Some(index);
            }
            row.offset = next_offset;
            next_offset += count;
        }
        debug_assert_eq!(next_offset, demand);

        if trim_cpu && self.staging.capacity() > demand.saturating_mul(2) {
            self.staging.clear();
            self.staging.shrink_to(demand.saturating_mul(2));
        }
        let mut reallocated = false;
        if self.gpu_buffer.is_none()
            || demand > self.gpu_capacity
            || (trim_gpu && self.gpu_capacity > demand.saturating_mul(2))
        {
            let new_cap = demand.saturating_mul(2).min(max_vertices);
            self.gpu_buffer = Some(create_sized_vertex_buffer::<PackedColoredVertex>(
                gpu.device(),
                new_cap,
            ));
            self.gpu_capacity = new_cap;
            reallocated = true;
        }

        let buf = self.gpu_buffer.as_ref().expect("nonempty layer has buffer");
        let elem_size = std::mem::size_of::<PackedColoredVertex>();
        if reallocated || full {
            self.staging.clear();
            self.staging.reserve(demand);
            for row in &mut self.rows {
                if !row.vertices.is_empty() {
                    self.staging.extend_from_slice(&row.vertices);
                }
                row.changed = false;
            }
            gpu.write_buffer(buf, 0, bytemuck::cast_slice(&self.staging));
        } else if any_len_changed || first_shifted_row.is_some() {
            // Upload only from the first row whose offset or length changed,
            // preserving zero-write locality for untouched leading rows.
            if let Some(start_row) = first_shifted_row
                .into_iter()
                .chain(self.rows.iter().position(|r| r.changed))
                .min()
            {
                let upload_offset = self.rows[start_row].offset;
                self.staging.clear();
                self.staging.reserve(demand.saturating_sub(upload_offset));
                for row in &mut self.rows[start_row..] {
                    if !row.vertices.is_empty() {
                        self.staging.extend_from_slice(&row.vertices);
                    }
                    row.changed = false;
                }
                if !self.staging.is_empty() {
                    gpu.write_buffer(
                        buf,
                        (upload_offset * elem_size) as u64,
                        bytemuck::cast_slice(&self.staging),
                    );
                }
            }
        } else if any_changed {
            // Same row lengths: upload only each dirty row in place.
            for row in &mut self.rows {
                if row.changed {
                    if !row.vertices.is_empty() {
                        gpu.write_buffer(
                            buf,
                            (row.offset * elem_size) as u64,
                            bytemuck::cast_slice(&row.vertices),
                        );
                    }
                    row.changed = false;
                }
            }
        }
        self.total_vertices = demand as u32;
    }

    /// Discard only exactly zero-area padding, never thin visible triangles.
    /// f64 arithmetic avoids overflow/underflow while testing f32 positions.
    pub(crate) fn append(vertices: &mut Vec<PackedColoredVertex>, cell: &[ColoredVertex]) {
        for triangle in cell.as_chunks::<3>().0 {
            let [a, b, c] = triangle.map(|v| v.position.map(f64::from));
            let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            if area != 0.0 {
                vertices.extend(
                    triangle
                        .iter()
                        .copied()
                        .map(PackedColoredVertex::from_colored_vertex),
                );
            }
        }
    }

    pub(crate) fn draw(&self, pass: &mut wgpu::RenderPass, pipeline: &wgpu::RenderPipeline) {
        if self.total_vertices == 0 {
            return;
        }
        if let Some(buffer) = &self.gpu_buffer {
            pass.set_pipeline(pipeline);
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw(0..self.total_vertices, 0..1);
        }
    }

    /// Returns `true` when the layer holds zero vertices across all rows.
    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.total_vertices == 0
    }

    /// Demand / held GPU / held CPU capacity, in vertices. No stored counters
    /// can conceal allocations: inspect the actual buffer sizes and Vec capacities.
    fn vertex_storage(&self) -> (usize, usize, usize) {
        let (demand, cpu) = self.rows.iter().fold((0, 0), |(d, c), row| {
            (d + row.vertices.len(), c + row.vertices.capacity())
        });
        let gpu = buffer_vertices(self.gpu_buffer.as_ref());
        (demand, gpu, cpu)
    }

    #[cfg(test)]
    pub(crate) fn storage_bytes(&self) -> (usize, usize, usize) {
        let (d, g, c) = self.vertex_storage();
        let size = std::mem::size_of::<PackedColoredVertex>();
        (d * size, g * size, c * size)
    }

    #[cfg(test)]
    pub(crate) fn buffers(&self) -> Vec<Option<wgpu::Buffer>> {
        self.rows
            .iter()
            .map(|r| {
                (!r.vertices.is_empty())
                    .then(|| self.gpu_buffer.clone())
                    .flatten()
            })
            .collect()
    }
}

fn buffer_vertices(buffer: Option<&wgpu::Buffer>) -> usize {
    buffer.map_or(0, |b| {
        b.size() as usize / std::mem::size_of::<PackedColoredVertex>()
    })
}

#[cfg(test)]
mod tests;
