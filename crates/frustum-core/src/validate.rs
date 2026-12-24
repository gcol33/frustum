//! Validation of a scene's camera and of the structure of its geometry arrays.
//!
//! A scene that passes [`Scene::validate`] has a camera that defines a view
//! and can be traversed without bounds checks: every flattened array holds whole triples, every mesh index
//! refers to an existing vertex, and per-vertex attributes have one entry
//! per vertex.

use thiserror::Error;

use crate::camera::CameraError;
use crate::geometry::{Mesh, PointCloud, Polyline};
use crate::scene::{Scene, SceneElement};

/// A defect in a scene, naming the camera field or the element and field at
/// fault.
///
/// `element` is the position of the element in [`Scene::elements`].
#[derive(Error, Debug, Clone, PartialEq)]
pub enum SceneError {
    /// The camera does not define a view.
    #[error(transparent)]
    Camera(#[from] CameraError),
    /// A flattened array of 3-vectors or of triangle indices has a length
    /// that is not a multiple of 3.
    #[error("element {element} ({kind}): `{field}` has length {len}, which is not a multiple of 3")]
    NotTriples {
        element: usize,
        kind: &'static str,
        field: &'static str,
        len: usize,
    },
    /// A per-vertex attribute does not have one entry per vertex.
    #[error("element {element} ({kind}): `{field}` has length {len}, expected {expected} to match `positions`")]
    LengthMismatch {
        element: usize,
        kind: &'static str,
        field: &'static str,
        len: usize,
        expected: usize,
    },
    /// A mesh index refers to a vertex that does not exist.
    #[error("element {element} (mesh): `indices[{at}]` is {index}, but the mesh has {vertex_count} vertices")]
    IndexOutOfRange {
        element: usize,
        at: usize,
        index: u32,
        vertex_count: usize,
    },
    /// A point size or line width is not a positive finite number.
    #[error("element {element} ({kind}): `{field}` is {value}, expected a positive finite number")]
    InvalidSize {
        element: usize,
        kind: &'static str,
        field: &'static str,
        value: f32,
    },
}

/// Checks on one element, reported against its position in the scene.
struct ElementCheck {
    element: usize,
    kind: &'static str,
}

impl ElementCheck {
    /// `values` holds whole triples; returns their number.
    fn triples<T>(&self, field: &'static str, values: &[T]) -> Result<usize, SceneError> {
        if values.len() % 3 != 0 {
            return Err(SceneError::NotTriples {
                element: self.element,
                kind: self.kind,
                field,
                len: values.len(),
            });
        }
        Ok(values.len() / 3)
    }

    fn length(&self, field: &'static str, len: usize, expected: usize) -> Result<(), SceneError> {
        if len != expected {
            return Err(SceneError::LengthMismatch {
                element: self.element,
                kind: self.kind,
                field,
                len,
                expected,
            });
        }
        Ok(())
    }

    fn size(&self, field: &'static str, value: f32) -> Result<(), SceneError> {
        if !(value.is_finite() && value > 0.0) {
            return Err(SceneError::InvalidSize {
                element: self.element,
                kind: self.kind,
                field,
                value,
            });
        }
        Ok(())
    }

    fn mesh(&self, mesh: &Mesh) -> Result<(), SceneError> {
        let vertex_count = self.triples("positions", &mesh.positions)?;
        self.triples("indices", &mesh.indices)?;
        if let Some((at, &index)) = mesh
            .indices
            .iter()
            .enumerate()
            .find(|(_, &index)| index as usize >= vertex_count)
        {
            return Err(SceneError::IndexOutOfRange {
                element: self.element,
                at,
                index,
                vertex_count,
            });
        }
        if let Some(normals) = &mesh.normals {
            self.length("normals", normals.len(), mesh.positions.len())?;
        }
        if let Some(scalars) = &mesh.scalars {
            self.length("scalars", scalars.len(), vertex_count)?;
        }
        Ok(())
    }

    fn point_cloud(&self, points: &PointCloud) -> Result<(), SceneError> {
        let point_count = self.triples("positions", &points.positions)?;
        if let Some(scalars) = &points.scalars {
            self.length("scalars", scalars.len(), point_count)?;
        }
        self.size("point_size", points.point_size)
    }

    fn polyline(&self, line: &Polyline) -> Result<(), SceneError> {
        self.triples("positions", &line.positions)?;
        self.size("line_width", line.line_width)
    }
}

impl Scene {
    /// Check the camera and the structure of every element's arrays.
    ///
    /// Returns the first defect found. Coordinate values are not inspected:
    /// non-finite or out-of-bounds positions leave the arrays well formed.
    pub fn validate(&self) -> Result<(), SceneError> {
        self.camera.validate()?;
        for (element, item) in self.elements.iter().enumerate() {
            match item {
                SceneElement::Mesh(mesh) => ElementCheck { element, kind: "mesh" }.mesh(mesh)?,
                SceneElement::PointCloud(points) => {
                    ElementCheck { element, kind: "point_cloud" }.point_cloud(points)?
                }
                SceneElement::Polyline(line) => {
                    ElementCheck { element, kind: "polyline" }.polyline(line)?
                }
                SceneElement::Axes(axes) => {
                    ElementCheck { element, kind: "axes" }.size("line_width", axes.line_width)?
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::Camera;
    use crate::geometry::{AxisBounds, AxisBundle};
    use crate::scene::Bounds;

    fn scene() -> Scene {
        Scene::new(
            Camera::perspective([0.0, 0.0, 5.0], [0.0, 0.0, 0.0], 45.0),
            Bounds { min: [-1.0; 3], max: [1.0; 3] },
        )
    }

    fn triangle() -> Vec<f32> {
        vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]
    }

    #[test]
    fn test_well_formed_scene_is_valid() {
        let scene = scene()
            .add_mesh(
                Mesh::new(triangle(), vec![0, 1, 2])
                    .with_normals([0.0, 0.0, 1.0].repeat(3))
                    .with_scalars(vec![0.0, 0.5, 1.0]),
            )
            .add_mesh(Mesh::new(vec![], vec![]))
            .add_point_cloud(PointCloud::new(triangle(), 4.0).with_scalars(vec![0.0; 3]))
            .add_polyline(Polyline::new(triangle(), 1.0))
            .add_axes(AxisBundle::new("axes", AxisBounds { min: [0.0; 3], max: [1.0; 3] }));
        assert_eq!(scene.validate(), Ok(()));
    }

    #[test]
    fn test_invalid_camera_is_rejected() {
        let mut scene = scene();
        scene.camera.up = [0.0, 0.0, 1.0];
        assert_eq!(
            scene.validate(),
            Err(SceneError::Camera(CameraError::UpParallelToView { up: [0.0, 0.0, 1.0] }))
        );
    }

    #[test]
    fn test_non_finite_positions_are_structurally_valid() {
        let scene = scene().add_mesh(Mesh::new(vec![f32::NAN; 9], vec![0, 1, 2]));
        assert_eq!(scene.validate(), Ok(()));
    }

    #[test]
    fn test_index_out_of_range_names_the_index() {
        let scene = scene()
            .add_polyline(Polyline::new(triangle(), 1.0))
            .add_mesh(Mesh::new(triangle(), vec![0, 1, 3]));
        assert_eq!(
            scene.validate(),
            Err(SceneError::IndexOutOfRange { element: 1, at: 2, index: 3, vertex_count: 3 })
        );
    }

    #[test]
    fn test_partial_triangle_is_rejected() {
        let scene = scene().add_mesh(Mesh::new(triangle(), vec![0, 1, 2, 0]));
        assert_eq!(
            scene.validate(),
            Err(SceneError::NotTriples { element: 0, kind: "mesh", field: "indices", len: 4 })
        );
    }

    #[test]
    fn test_partial_position_is_rejected() {
        let scene = scene().add_point_cloud(PointCloud::new(vec![0.0, 1.0], 4.0));
        assert_eq!(
            scene.validate(),
            Err(SceneError::NotTriples { element: 0, kind: "point_cloud", field: "positions", len: 2 })
        );
    }

    #[test]
    fn test_attribute_lengths_must_match_positions() {
        let normals = scene().add_mesh(Mesh::new(triangle(), vec![0, 1, 2]).with_normals(vec![0.0; 3]));
        assert_eq!(
            normals.validate(),
            Err(SceneError::LengthMismatch { element: 0, kind: "mesh", field: "normals", len: 3, expected: 9 })
        );

        let scalars = scene().add_point_cloud(PointCloud::new(triangle(), 4.0).with_scalars(vec![0.0; 2]));
        assert_eq!(
            scalars.validate(),
            Err(SceneError::LengthMismatch { element: 0, kind: "point_cloud", field: "scalars", len: 2, expected: 3 })
        );
    }

    #[test]
    fn test_sizes_must_be_positive_and_finite() {
        for bad in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert!(matches!(
                scene().add_point_cloud(PointCloud::new(triangle(), bad)).validate(),
                Err(SceneError::InvalidSize { field: "point_size", .. })
            ));
            assert!(matches!(
                scene().add_polyline(Polyline::new(triangle(), bad)).validate(),
                Err(SceneError::InvalidSize { field: "line_width", .. })
            ));
        }
    }
}
