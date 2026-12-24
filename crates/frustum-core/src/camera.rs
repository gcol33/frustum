//! Camera definition with explicit parameters and matrix generation.

use glam::{Mat4, Vec3};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Sine of the smallest accepted angle between `up` and the view direction.
/// Below it the camera's right axis is lost in single-precision rounding.
const MIN_UP_SINE: f32 = 1e-6;

/// A camera that does not define a view, naming the field at fault.
#[derive(Error, Debug, Clone, PartialEq)]
pub enum CameraError {
    /// A field holds NaN or an infinite value.
    #[error("camera `{field}` contains a NaN or infinite value")]
    NonFinite { field: &'static str },
    /// `position` and `target` do not define a view direction.
    #[error("camera `position` {position:?} and `target` {target:?} coincide, so there is no view direction")]
    NoViewDirection {
        position: [f32; 3],
        target: [f32; 3],
    },
    /// `up` is zero or parallel to the view direction, which leaves the
    /// rotation about that direction undefined.
    #[error("camera `up` {up:?} is zero or parallel to the view direction; choose an `up` vector that is not, such as [0, 0, -1] for a view along the y axis")]
    UpParallelToView { up: [f32; 3] },
    /// The clipping planes do not satisfy 0 < near < far.
    #[error("camera `near` is {near} and `far` is {far}, expected 0 < near < far")]
    ClippingPlanes { near: f32, far: f32 },
    /// The field of view or view height is out of range.
    #[error("camera `fov_or_height` is {value}, expected {expected}")]
    FovOrHeight { value: f32, expected: &'static str },
}

/// Projection type for the camera.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Projection {
    Perspective,
    Orthographic,
}

/// Camera with explicit position, target, and projection parameters.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Camera {
    /// Camera position in world coordinates.
    pub position: [f32; 3],
    /// Point the camera is looking at.
    pub target: [f32; 3],
    /// Up vector for camera orientation. Must not be parallel to the view
    /// direction from `position` to `target`.
    pub up: [f32; 3],
    /// Projection type.
    pub projection: Projection,
    /// Near clipping plane distance.
    pub near: f32,
    /// Far clipping plane distance.
    pub far: f32,
    /// Field of view in degrees (perspective) or view height (orthographic).
    pub fov_or_height: f32,
}

impl Camera {
    /// Create a new perspective camera with `up` along +y. For a view along
    /// the y axis, set `up` to another direction.
    pub fn perspective(position: [f32; 3], target: [f32; 3], fov_degrees: f32) -> Self {
        Self {
            position,
            target,
            up: [0.0, 1.0, 0.0],
            projection: Projection::Perspective,
            near: 0.1,
            far: 1000.0,
            fov_or_height: fov_degrees,
        }
    }

    /// Create a new orthographic camera with `up` along +y. For a view along
    /// the y axis, set `up` to another direction.
    pub fn orthographic(position: [f32; 3], target: [f32; 3], view_height: f32) -> Self {
        Self {
            position,
            target,
            up: [0.0, 1.0, 0.0],
            projection: Projection::Orthographic,
            near: 0.1,
            far: 1000.0,
            fov_or_height: view_height,
        }
    }

    /// Check that the camera defines a view: all values finite, `position`
    /// and `target` apart, `up` not parallel to the view direction,
    /// 0 < near < far, and a field of view between 0 and 180 degrees or a
    /// positive view height.
    ///
    /// Returns the first defect found.
    pub fn validate(&self) -> Result<(), CameraError> {
        let finite = |field, values: &[f32]| {
            if values.iter().all(|v| v.is_finite()) {
                Ok(())
            } else {
                Err(CameraError::NonFinite { field })
            }
        };
        finite("position", &self.position)?;
        finite("target", &self.target)?;
        finite("up", &self.up)?;
        finite("near", &[self.near])?;
        finite("far", &[self.far])?;
        finite("fov_or_height", &[self.fov_or_height])?;

        let direction = (Vec3::from_array(self.target) - Vec3::from_array(self.position)).normalize_or_zero();
        if direction == Vec3::ZERO {
            return Err(CameraError::NoViewDirection {
                position: self.position,
                target: self.target,
            });
        }
        let up = Vec3::from_array(self.up).normalize_or_zero();
        if direction.cross(up).length() < MIN_UP_SINE {
            return Err(CameraError::UpParallelToView { up: self.up });
        }

        if !(0.0 < self.near && self.near < self.far) {
            return Err(CameraError::ClippingPlanes { near: self.near, far: self.far });
        }

        let (max, expected) = match self.projection {
            Projection::Perspective => (180.0, "a field of view between 0 and 180 degrees"),
            Projection::Orthographic => (f32::INFINITY, "a positive view height"),
        };
        if !(0.0 < self.fov_or_height && self.fov_or_height < max) {
            return Err(CameraError::FovOrHeight { value: self.fov_or_height, expected });
        }
        Ok(())
    }

    /// Compute the view matrix (world → camera space).
    pub fn view_matrix(&self) -> Mat4 {
        let eye = Vec3::from_array(self.position);
        let target = Vec3::from_array(self.target);
        let up = Vec3::from_array(self.up);
        Mat4::look_at_rh(eye, target, up)
    }

    /// Compute the projection matrix for the given aspect ratio.
    ///
    /// Uses wgpu/Vulkan NDC convention:
    /// - Right-handed coordinate system
    /// - Y-up in clip space
    /// - Z in [0, 1] (not [-1, 1] like OpenGL)
    pub fn projection_matrix(&self, aspect_ratio: f32) -> Mat4 {
        match self.projection {
            Projection::Perspective => {
                let fov_radians = self.fov_or_height.to_radians();
                // perspective_rh uses Vulkan/wgpu NDC (Z in [0, 1])
                Mat4::perspective_rh(fov_radians, aspect_ratio, self.near, self.far)
            }
            Projection::Orthographic => {
                let half_height = self.fov_or_height / 2.0;
                let half_width = half_height * aspect_ratio;
                // orthographic_rh uses Vulkan/wgpu NDC (Z in [0, 1])
                Mat4::orthographic_rh(
                    -half_width,
                    half_width,
                    -half_height,
                    half_height,
                    self.near,
                    self.far,
                )
            }
        }
    }

    /// Compute the combined view-projection matrix.
    pub fn view_projection_matrix(&self, aspect_ratio: f32) -> Mat4 {
        self.projection_matrix(aspect_ratio) * self.view_matrix()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_perspective_camera_matrices() {
        let camera = Camera::perspective([0.0, 0.0, 5.0], [0.0, 0.0, 0.0], 45.0);
        let view = camera.view_matrix();
        let proj = camera.projection_matrix(1.0);
        let vp = camera.view_projection_matrix(1.0);

        // View matrix should transform camera position to origin
        let cam_pos = Vec3::new(0.0, 0.0, 5.0);
        let transformed = view.transform_point3(cam_pos);
        assert!((transformed.z - 0.0).abs() < 1e-5, "Camera should be at origin in view space");

        // VP matrix should be product of projection and view
        let expected_vp = proj * view;
        assert_eq!(vp, expected_vp);
    }

    #[test]
    fn test_orthographic_camera_matrices() {
        let camera = Camera::orthographic([0.0, 0.0, 5.0], [0.0, 0.0, 0.0], 10.0);
        let proj = camera.projection_matrix(1.0);

        // Orthographic projection should not have perspective division
        // Points at different Z should project to same XY
        let p1 = proj.project_point3(Vec3::new(1.0, 1.0, -1.0));
        let p2 = proj.project_point3(Vec3::new(1.0, 1.0, -2.0));
        assert!((p1.x - p2.x).abs() < 1e-5);
        assert!((p1.y - p2.y).abs() < 1e-5);
    }

    fn camera(edit: impl Fn(&mut Camera)) -> Camera {
        let mut camera = Camera::perspective([1.0, 2.0, 5.0], [0.0, 0.0, 0.0], 45.0);
        edit(&mut camera);
        camera
    }

    #[test]
    fn test_up_parallel_to_view_is_rejected() {
        for up in [[0.0, 1.0, 0.0], [0.0, -3.0, 0.0]] {
            let mut top_down = Camera::orthographic([0.3, 5.0, 0.1], [0.3, 0.0, 0.1], 4.0);
            top_down.up = up;
            assert!(!top_down.view_matrix().is_finite());
            assert_eq!(top_down.validate(), Err(CameraError::UpParallelToView { up }));
        }

        let mut oblique = Camera::perspective([0.7, 1.9, 0.3], [0.0, 0.0, 0.0], 45.0);
        oblique.up = [2.1, 5.7, 0.9];
        assert_eq!(oblique.validate(), Err(CameraError::UpParallelToView { up: oblique.up }));

        assert_eq!(camera(|c| c.up = [0.0; 3]).validate(), Err(CameraError::UpParallelToView { up: [0.0; 3] }));
    }

    #[test]
    fn test_steep_view_is_accepted_and_has_a_finite_view_matrix() {
        let steep = camera(|c| c.position = [0.0005, 5.0, 0.0]);
        assert_eq!(steep.validate(), Ok(()));
        assert!(steep.view_matrix().is_finite());

        let mut top_down = Camera::orthographic([0.0, 5.0, 0.0], [0.0, 0.0, 0.0], 4.0);
        top_down.up = [0.0, 0.0, -1.0];
        assert_eq!(top_down.validate(), Ok(()));
    }

    #[test]
    fn test_camera_without_a_view_direction_is_rejected() {
        assert!(matches!(
            camera(|c| c.position = c.target).validate(),
            Err(CameraError::NoViewDirection { .. })
        ));
        assert_eq!(
            camera(|c| c.target[1] = f32::NAN).validate(),
            Err(CameraError::NonFinite { field: "target" })
        );
    }

    #[test]
    fn test_projection_parameters_are_checked() {
        for (near, far) in [(0.0, 10.0), (-1.0, 10.0), (10.0, 10.0), (11.0, 10.0)] {
            assert_eq!(
                camera(|c| (c.near, c.far) = (near, far)).validate(),
                Err(CameraError::ClippingPlanes { near, far })
            );
        }
        for fov in [0.0, -45.0, 180.0] {
            assert!(matches!(
                camera(|c| c.fov_or_height = fov).validate(),
                Err(CameraError::FovOrHeight { .. })
            ));
        }
        let wide = Camera::orthographic([0.0, 0.0, 5.0], [0.0, 0.0, 0.0], 500.0);
        assert_eq!(wide.validate(), Ok(()));
    }
}
