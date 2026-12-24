//! Geometry probes of the audit bundle, measured from the projected
//! primitives and from the depth buffer of the rendered frame.

use glam::{Mat4, Vec3, Vec4};

use crate::audit::{BoundsSummary, DepthStats, GeometryProbes};
use crate::batch::SceneBatches;

/// Depth the buffer is cleared to; a pixel still holding it was not drawn.
pub(crate) const FAR_DEPTH: f32 = 1.0;

/// Two edges count as parallel, and their triangle as zero-area, when the
/// sine of the angle between them is below this.
const DEGENERATE_SINE: f32 = 1e-6;

// One bit per plane of the clip volume -w <= x, y <= w, 0 <= z <= w
const LEFT: u8 = 1;
const RIGHT: u8 = 1 << 1;
const BOTTOM: u8 = 1 << 2;
const TOP: u8 = 1 << 3;
const NEAR: u8 = 1 << 4;
const FAR: u8 = 1 << 5;

/// Planes of the clip volume that `clip` lies outside of.
fn outcode(clip: Vec4) -> u8 {
    let mut code = 0;
    if clip.x < -clip.w {
        code |= LEFT;
    }
    if clip.x > clip.w {
        code |= RIGHT;
    }
    if clip.y < -clip.w {
        code |= BOTTOM;
    }
    if clip.y > clip.w {
        code |= TOP;
    }
    if clip.z < 0.0 {
        code |= NEAR;
    }
    if clip.z > clip.w {
        code |= FAR;
    }
    code
}

/// Running tally over the primitives of a frame.
struct Tally {
    view_proj: Mat4,
    ndc_min: Vec3,
    ndc_max: Vec3,
    degenerate: u32,
    clipped: u32,
    backface: u32,
    visible: bool,
    invalid: bool,
}

impl Tally {
    fn new(view_proj: Mat4) -> Self {
        Self {
            view_proj,
            ndc_min: Vec3::INFINITY,
            ndc_max: Vec3::NEG_INFINITY,
            degenerate: 0,
            clipped: 0,
            backface: 0,
            visible: false,
            invalid: false,
        }
    }

    /// Project the vertices of one primitive. Returns None, and records the
    /// primitive as invalid, when a projected coordinate is not finite.
    fn project<const N: usize>(&mut self, vertices: [[f32; 3]; N]) -> Option<[Vec4; N]> {
        let clip = vertices.map(|v| self.view_proj * Vec3::from_array(v).extend(1.0));
        if clip.iter().any(|c| !c.is_finite()) {
            self.invalid = true;
            return None;
        }
        for c in clip.iter().filter(|c| c.w > 0.0) {
            let ndc = c.truncate() / c.w;
            self.ndc_min = self.ndc_min.min(ndc);
            self.ndc_max = self.ndc_max.max(ndc);
        }
        Some(clip)
    }

    /// Record clipping and visibility of a primitive from the outcodes of
    /// its vertices. A primitive whose vertices all lie outside one plane
    /// cannot intersect the clip volume; any other is taken to intersect it.
    fn classify(&mut self, clip: &[Vec4]) {
        let codes = clip.iter().map(|&c| outcode(c));
        let any = codes.clone().fold(0, |acc, code| acc | code);
        let all = codes.fold(u8::MAX, |acc, code| acc & code);
        if any & (NEAR | FAR) != 0 {
            self.clipped += 1;
        }
        if all == 0 {
            self.visible = true;
        }
    }

    fn triangle(&mut self, vertices: [[f32; 3]; 3]) {
        let Some(clip) = self.project(vertices) else {
            return;
        };

        let [p0, p1, p2] = vertices.map(Vec3::from_array);
        let (edge1, edge2) = (p1 - p0, p2 - p0);
        if edge1.cross(edge2).length() <= DEGENERATE_SINE * edge1.length() * edge2.length() {
            self.degenerate += 1;
            return;
        }

        self.classify(&clip);

        // Winding on screen is defined once all three vertices project
        if clip.iter().all(|c| c.w > 0.0) {
            let [a, b, c] = clip.map(|c| c.truncate().truncate() / c.w);
            if (b - a).perp_dot(c - a) < 0.0 {
                self.backface += 1;
            }
        }
    }

    fn segment(&mut self, start: [f32; 3], end: [f32; 3]) {
        let Some(clip) = self.project([start, end]) else {
            return;
        };
        if start == end {
            self.degenerate += 1;
            return;
        }
        self.classify(&clip);
    }

    fn point(&mut self, position: [f32; 3]) {
        if let Some(clip) = self.project([position]) {
            self.classify(&clip);
        }
    }
}

/// Statistics of a depth buffer over the pixels geometry was drawn to.
fn depth_stats(depth: &[f32]) -> DepthStats {
    let mut min = f32::INFINITY;
    let mut max = f32::NEG_INFINITY;
    let mut sum = 0.0f64;
    let mut drawn = 0usize;
    for &d in depth.iter().filter(|&&d| d < FAR_DEPTH) {
        min = min.min(d);
        max = max.max(d);
        sum += d as f64;
        drawn += 1;
    }

    if drawn == 0 {
        return DepthStats {
            min: FAR_DEPTH,
            max: FAR_DEPTH,
            mean: FAR_DEPTH,
            far_plane_percentage: 100.0,
        };
    }
    DepthStats {
        min,
        max,
        mean: (sum / drawn as f64) as f32,
        far_plane_percentage: ((depth.len() - drawn) as f64 / depth.len() as f64 * 100.0) as f32,
    }
}

/// Measure the probes of a frame: `batches` are the primitives drawn with
/// `view_proj`, `depth` is the depth buffer after drawing, one value per
/// pixel.
pub(crate) fn geometry_probes(batches: &SceneBatches, view_proj: Mat4, depth: &[f32]) -> GeometryProbes {
    let mut tally = Tally::new(view_proj);

    for triangle in batches.mesh.chunks_exact(3) {
        tally.triangle([triangle[0].position, triangle[1].position, triangle[2].position]);
    }
    for segment in &batches.segments {
        tally.segment(segment.start, segment.end);
    }
    for point in &batches.points {
        tally.point(point.position);
    }

    let ndc_bounds = (tally.ndc_min.cmple(tally.ndc_max).all()).then(|| BoundsSummary {
        min: tally.ndc_min.to_array(),
        max: tally.ndc_max.to_array(),
        center: ((tally.ndc_min + tally.ndc_max) / 2.0).to_array(),
        extent: (tally.ndc_max - tally.ndc_min).to_array(),
    });

    GeometryProbes {
        ndc_bounds,
        depth_stats: depth_stats(depth),
        degenerate_count: tally.degenerate,
        clipped_count: tally.clipped,
        backface_count: tally.backface,
        geometry_visible: tally.visible,
        has_invalid_values: tally.invalid,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::{PointInstance, SegmentInstance};
    use crate::{Vertex, NO_CMAP};
    use frustum_core::Camera;

    fn view_proj() -> Mat4 {
        Camera::perspective([0.0, 0.0, 5.0], [0.0, 0.0, 0.0], 90.0).view_projection_matrix(1.0)
    }

    fn triangle(vertices: [[f32; 3]; 3]) -> Vec<Vertex> {
        vertices
            .iter()
            .map(|&position| Vertex { position, normal: [0.0, 0.0, 1.0], color: [1.0; 3], cmap: NO_CMAP })
            .collect()
    }

    fn probe(batches: &SceneBatches) -> GeometryProbes {
        geometry_probes(batches, view_proj(), &[])
    }

    const FRONT_FACING: [[f32; 3]; 3] = [[-1.0, -1.0, 0.0], [1.0, -1.0, 0.0], [0.0, 1.0, 0.0]];

    #[test]
    fn test_front_facing_triangle_inside_the_frustum() {
        let batches = SceneBatches { mesh: triangle(FRONT_FACING), ..Default::default() };
        let probes = probe(&batches);
        assert!(probes.geometry_visible);
        assert_eq!((probes.degenerate_count, probes.clipped_count, probes.backface_count), (0, 0, 0));

        // At distance 5 with a 90 degree field of view the half extent is 5
        let ndc = probes.ndc_bounds.unwrap();
        assert!((ndc.min[0] + 0.2).abs() < 1e-5 && (ndc.max[0] - 0.2).abs() < 1e-5, "{:?}", ndc);
        assert!((ndc.min[1] + 0.2).abs() < 1e-5 && (ndc.max[1] - 0.2).abs() < 1e-5, "{:?}", ndc);
    }

    #[test]
    fn test_reversed_winding_is_back_facing() {
        let [a, b, c] = FRONT_FACING;
        let batches = SceneBatches { mesh: triangle([a, c, b]), ..Default::default() };
        assert_eq!(probe(&batches).backface_count, 1);
    }

    #[test]
    fn test_triangle_across_the_near_plane_is_clipped_and_visible() {
        let batches = SceneBatches {
            mesh: triangle([[-1.0, -1.0, 0.0], [1.0, -1.0, 0.0], [0.0, 0.0, 6.0]]),
            ..Default::default()
        };
        let probes = probe(&batches);
        assert_eq!(probes.clipped_count, 1);
        assert!(probes.geometry_visible);
    }

    #[test]
    fn test_triangle_beside_the_frustum_is_neither_clipped_nor_visible() {
        let batches = SceneBatches {
            mesh: triangle([[20.0, -1.0, 0.0], [22.0, -1.0, 0.0], [21.0, 1.0, 0.0]]),
            ..Default::default()
        };
        let probes = probe(&batches);
        assert_eq!(probes.clipped_count, 0);
        assert!(!probes.geometry_visible);
    }

    #[test]
    fn test_collinear_triangle_and_zero_length_segment_are_degenerate() {
        let batches = SceneBatches {
            mesh: triangle([[0.0, 0.0, 0.0], [1.0, 1.0, 0.0], [2.0, 2.0, 0.0]]),
            segments: vec![SegmentInstance { start: [1.0; 3], end: [1.0; 3], color: [1.0; 3], width: 1.0 }],
            ..Default::default()
        };
        let probes = probe(&batches);
        assert_eq!(probes.degenerate_count, 2);
        assert!(!probes.geometry_visible);
    }

    #[test]
    fn test_points_and_segments_count_towards_visibility_and_clipping() {
        let behind = [0.0, 0.0, 9.0];
        let batches = SceneBatches {
            points: vec![PointInstance { position: behind, size: 4.0, color: [1.0; 3] }],
            segments: vec![SegmentInstance { start: behind, end: [0.0, 1.0, 9.0], color: [1.0; 3], width: 1.0 }],
            ..Default::default()
        };
        let probes = probe(&batches);
        assert_eq!(probes.clipped_count, 2);
        assert!(!probes.geometry_visible);

        let batches = SceneBatches {
            points: vec![PointInstance { position: [0.0; 3], size: 4.0, color: [1.0; 3] }],
            ..Default::default()
        };
        assert!(probe(&batches).geometry_visible);
    }

    #[test]
    fn test_non_finite_vertex_is_reported_and_leaves_the_bounds_alone() {
        let batches = SceneBatches {
            mesh: triangle([[f32::NAN, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]),
            ..Default::default()
        };
        let probes = probe(&batches);
        assert!(probes.has_invalid_values);
        assert!(probes.ndc_bounds.is_none());
        assert!(!probes.geometry_visible);
    }

    #[test]
    fn test_empty_frame_has_no_bounds_and_far_depth() {
        let probes = geometry_probes(&SceneBatches::default(), view_proj(), &[FAR_DEPTH; 4]);
        assert!(probes.ndc_bounds.is_none());
        assert!(!probes.geometry_visible);
        assert_eq!(probes.depth_stats.far_plane_percentage, 100.0);
        assert_eq!(probes.depth_stats.mean, FAR_DEPTH);
    }

    #[test]
    fn test_depth_stats_cover_drawn_pixels_only() {
        let stats = depth_stats(&[0.2, 0.4, FAR_DEPTH, FAR_DEPTH]);
        assert_eq!((stats.min, stats.max), (0.2, 0.4));
        assert!((stats.mean - 0.3).abs() < 1e-6);
        assert_eq!(stats.far_plane_percentage, 50.0);
    }
}
