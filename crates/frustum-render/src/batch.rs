//! Conversion of a validated scene into the vertex and instance arrays the
//! pipelines draw.

use frustum_core::scene::SceneElement;
use frustum_core::{Colormap, Material, Mesh, PointCloud, ScalarMappedMaterial, Scene};
use glam::Vec3;

use crate::primitives::ExpandedLabel;
use crate::screen::{PointInstance, SegmentInstance};
use crate::{Vertex, NO_CMAP};

// sRGB colours of primitives without a material
const DEFAULT_MESH_COLOR: [f32; 3] = [0.7, 0.7, 0.7];
const DEFAULT_POINT_COLOR: [f32; 3] = [1.0, 0.5, 0.0];
const DEFAULT_LINE_COLOR: [f32; 3] = [0.2, 0.8, 0.2];
const AXIS_COLOR: [f32; 3] = [0.8, 0.8, 0.8];
const LABEL_COLOR: [f32; 3] = [0.9, 0.9, 0.9];

/// Label height as a fraction of the largest extent of the scene bounds.
const LABEL_SIZE_FRACTION: f32 = 0.03;

/// Everything one frame draws, grouped by pipeline.
#[derive(Default)]
pub(crate) struct SceneBatches {
    /// Triangle list, three vertices per triangle.
    pub mesh: Vec<Vertex>,
    pub points: Vec<PointInstance>,
    pub segments: Vec<SegmentInstance>,
    pub labels: Vec<ExpandedLabel>,
}

/// Normalised position of a scalar in the material's range, or None when
/// the scalar is not finite.
fn scalar_to_t(scalar: f32, material: &ScalarMappedMaterial) -> Option<f32> {
    if !scalar.is_finite() {
        return None;
    }
    let [min, max] = material.range;
    let t = if max > min {
        (scalar - min) / (max - min)
    } else {
        0.5
    };
    Some(if material.clamp { t.clamp(0.0, 1.0) } else { t })
}

/// Colour of a scalar under a material's colormap.
fn scalar_to_color(scalar: f32, material: &ScalarMappedMaterial) -> [f32; 3] {
    let Some(t) = scalar_to_t(scalar, material) else {
        let [r, g, b, _] = material.missing_color;
        return [r, g, b];
    };

    match Colormap::from_name(&material.colormap) {
        Some(cmap) => cmap.sample(t),
        // Unknown colormap: grayscale
        None => [t.clamp(0.0, 1.0); 3],
    }
}

/// Colormap coordinate `[t, row]` for a scalar, or NO_CMAP when the scalar is
/// missing or the colormap name is unknown (the vertex colour applies then).
fn scalar_to_cmap(scalar: f32, material: &ScalarMappedMaterial) -> [f32; 2] {
    match (scalar_to_t(scalar, material), Colormap::from_name(&material.colormap)) {
        (Some(t), Some(cmap)) => [t.clamp(0.0, 1.0), cmap.index() as f32],
        _ => NO_CMAP,
    }
}

/// Colour of a primitive as a whole: the solid colour, or the middle of the
/// range of a scalar-mapped material.
fn uniform_color(material: Option<&Material>, default: [f32; 3]) -> [f32; 3] {
    match material {
        Some(Material::Solid(m)) => [m.color[0], m.color[1], m.color[2]],
        Some(Material::ScalarMapped(m)) => scalar_to_color((m.range[0] + m.range[1]) / 2.0, m),
        None => default,
    }
}

/// The scalars and the material that maps them, when an element has both.
fn scalar_mapping<'a>(
    scalars: &'a Option<Vec<f32>>,
    material: Option<&'a Material>,
) -> Option<(&'a [f32], &'a ScalarMappedMaterial)> {
    match (scalars, material) {
        (Some(scalars), Some(Material::ScalarMapped(mapped))) => Some((scalars, mapped)),
        _ => None,
    }
}

fn vec3_at(values: &[f32], i: usize) -> [f32; 3] {
    [values[i * 3], values[i * 3 + 1], values[i * 3 + 2]]
}

fn push_mesh(mesh: &Mesh, scene: &Scene, out: &mut Vec<Vertex>) {
    let material = mesh.material_id.as_deref().and_then(|id| scene.get_material(id));
    let mapping = scalar_mapping(&mesh.scalars, material);
    let flat_color = uniform_color(material, DEFAULT_MESH_COLOR);

    for triangle in mesh.indices.chunks_exact(3) {
        let corners = [triangle[0] as usize, triangle[1] as usize, triangle[2] as usize];
        let [p0, p1, p2] = corners.map(|i| Vec3::from_array(vec3_at(&mesh.positions, i)));
        let face_normal = (p1 - p0).cross(p2 - p0).normalize_or_zero().to_array();

        for i in corners {
            let normal = match &mesh.normals {
                Some(normals) => vec3_at(normals, i),
                None => face_normal,
            };
            let (color, cmap) = match mapping {
                Some((scalars, mapped)) => {
                    (scalar_to_color(scalars[i], mapped), scalar_to_cmap(scalars[i], mapped))
                }
                None => (flat_color, NO_CMAP),
            };
            out.push(Vertex {
                position: vec3_at(&mesh.positions, i),
                normal,
                color,
                cmap,
            });
        }
    }
}

fn push_points(points: &PointCloud, scene: &Scene, out: &mut Vec<PointInstance>) {
    let material = points.material_id.as_deref().and_then(|id| scene.get_material(id));
    let mapping = scalar_mapping(&points.scalars, material);
    let flat_color = uniform_color(material, DEFAULT_POINT_COLOR);

    for i in 0..points.len() {
        out.push(PointInstance {
            position: vec3_at(&points.positions, i),
            size: points.point_size,
            color: match mapping {
                Some((scalars, mapped)) => scalar_to_color(scalars[i], mapped),
                None => flat_color,
            },
        });
    }
}

/// One segment per pair of consecutive vertices of a polyline.
fn push_segments(positions: &[f32], width: f32, color: [f32; 3], out: &mut Vec<SegmentInstance>) {
    let vertex_count = positions.len() / 3;
    for i in 1..vertex_count {
        out.push(SegmentInstance {
            start: vec3_at(positions, i - 1),
            end: vec3_at(positions, i),
            color,
            width,
        });
    }
}

/// Convert the elements of a scene that passed [`Scene::validate`].
pub(crate) fn build_batches(scene: &Scene) -> SceneBatches {
    let mut batches = SceneBatches::default();

    for element in &scene.elements {
        match element {
            SceneElement::Mesh(mesh) => push_mesh(mesh, scene, &mut batches.mesh),
            SceneElement::PointCloud(points) => push_points(points, scene, &mut batches.points),
            SceneElement::Polyline(line) => {
                let material = line.material_id.as_deref().and_then(|id| scene.get_material(id));
                let color = uniform_color(material, DEFAULT_LINE_COLOR);
                push_segments(&line.positions, line.line_width, color, &mut batches.segments);
            }
            SceneElement::Axes(axes) => {
                let (polylines, axis_labels) = axes.expand();
                for line in &polylines {
                    push_segments(&line.positions, line.line_width, AXIS_COLOR, &mut batches.segments);
                }

                let extent = Vec3::from_array(scene.bounds.max) - Vec3::from_array(scene.bounds.min);
                let size = extent.max_element().max(0.0) * LABEL_SIZE_FRACTION;
                batches.labels.extend(axis_labels.into_iter().map(|label| ExpandedLabel {
                    position: label.position,
                    text: label.text,
                    size,
                    color: LABEL_COLOR,
                }));
            }
        }
    }

    batches
}

#[cfg(test)]
mod tests {
    use super::*;
    use frustum_core::scene::Bounds;
    use frustum_core::{AxisBounds, AxisBundle, Camera, Polyline, TickSpec};

    fn scene() -> Scene {
        Scene::new(
            Camera::perspective([0.0, 0.0, 5.0], [0.0, 0.0, 0.0], 45.0),
            Bounds { min: [-1.0; 3], max: [1.0; 3] },
        )
    }

    #[test]
    fn test_each_point_carries_the_size_of_its_cloud() {
        let scene = scene()
            .add_point_cloud(PointCloud::new(vec![0.0; 6], 2.0))
            .add_point_cloud(PointCloud::new(vec![0.0; 3], 9.0));

        let sizes: Vec<f32> = build_batches(&scene).points.iter().map(|p| p.size).collect();
        assert_eq!(sizes, vec![2.0, 2.0, 9.0]);
    }

    #[test]
    fn test_segments_carry_the_width_of_their_polyline_or_axes() {
        let axes = AxisBundle::new("axes", AxisBounds { min: [0.0; 3], max: [1.0; 3] })
            .with_ticks(TickSpec::None)
            .with_line_width(3.0);
        let scene = scene()
            .add_polyline(Polyline::new(vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0], 5.0))
            .add_axes(axes);

        let widths: Vec<f32> = build_batches(&scene).segments.iter().map(|s| s.width).collect();
        assert_eq!(widths, vec![5.0, 5.0, 3.0, 3.0, 3.0]);
    }

    #[test]
    fn test_polyline_segments_join_consecutive_vertices() {
        let scene = scene()
            .add_polyline(Polyline::new(vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0], 1.0));

        let segments = build_batches(&scene).segments;
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].end, segments[1].start);
        assert_eq!(segments[1].end, [1.0, 1.0, 0.0]);
    }
}
