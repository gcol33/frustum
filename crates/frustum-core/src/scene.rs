//! Scene definition as an immutable container for geometry and camera.

use serde::{Deserialize, Serialize};

use crate::camera::Camera;
use crate::geometry::{AxisBundle, Mesh, PointCloud, Polyline};
use crate::lighting::Light;
use crate::materials::Material;

/// 64-bit FNV-1a hash.
fn fnv1a_64(bytes: &[u8]) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    bytes
        .iter()
        .fold(OFFSET_BASIS, |hash, &byte| (hash ^ u64::from(byte)).wrapping_mul(PRIME))
}

/// A scene element that can be rendered.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SceneElement {
    PointCloud(PointCloud),
    Polyline(Polyline),
    Mesh(Mesh),
    Axes(AxisBundle),
}

/// Axis-aligned bounding box.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Bounds {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

/// A complete scene with camera, geometry, and explicit bounds.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Scene {
    /// Camera for viewing the scene.
    pub camera: Camera,
    /// All geometry elements in the scene.
    pub elements: Vec<SceneElement>,
    /// Materials available in the scene.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub materials: Vec<Material>,
    /// Optional directional light for Lambertian shading.
    /// If None, meshes render with flat colors (no lighting).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light: Option<Light>,
    /// Explicit scene bounds.
    pub bounds: Bounds,
}

impl Scene {
    /// Create a new scene with the given camera and bounds.
    pub fn new(camera: Camera, bounds: Bounds) -> Self {
        Self {
            camera,
            elements: Vec::new(),
            materials: Vec::new(),
            light: None,
            bounds,
        }
    }

    /// Set the directional light for the scene.
    pub fn with_light(mut self, light: Light) -> Self {
        self.light = Some(light);
        self
    }

    /// Add a material to the scene.
    pub fn add_material(mut self, material: Material) -> Self {
        self.materials.push(material);
        self
    }

    /// Look up a material by ID.
    pub fn get_material(&self, id: &str) -> Option<&Material> {
        self.materials.iter().find(|m| m.id() == id)
    }

    /// Add a point cloud to the scene.
    pub fn add_point_cloud(mut self, pc: PointCloud) -> Self {
        self.elements.push(SceneElement::PointCloud(pc));
        self
    }

    /// Add a polyline to the scene.
    pub fn add_polyline(mut self, line: Polyline) -> Self {
        self.elements.push(SceneElement::Polyline(line));
        self
    }

    /// Add a mesh to the scene.
    pub fn add_mesh(mut self, mesh: Mesh) -> Self {
        self.elements.push(SceneElement::Mesh(mesh));
        self
    }

    /// Add coordinate axes to the scene.
    pub fn add_axes(mut self, axes: AxisBundle) -> Self {
        self.elements.push(SceneElement::Axes(axes));
        self
    }

    /// Serialize the scene to JSON.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    /// Hash identifying the scene's content: the 64-bit FNV-1a hash of the
    /// UTF-8 bytes of [`Scene::to_json`], as 16 lowercase hex digits.
    ///
    /// The algorithm is fixed, so the hash can be compared across machines
    /// and toolchains and recomputed from a saved scene file. It detects
    /// differing scenes; it does not protect against deliberate collisions.
    pub fn content_hash(&self) -> Result<String, serde_json::Error> {
        Ok(format!("{:016x}", fnv1a_64(self.to_json()?.as_bytes())))
    }

    /// Deserialize a scene from JSON.
    pub fn from_json(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(json)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene(position: [f32; 3]) -> Scene {
        Scene::new(
            Camera::perspective(position, [0.0, 0.0, 0.0], 45.0),
            Bounds { min: [-1.0; 3], max: [1.0; 3] },
        )
        .add_mesh(Mesh::new(
            vec![0.0, 0.5, 0.0, -0.5, -0.5, 0.0, 0.5, -0.5, 0.0],
            vec![0, 1, 2],
        ))
    }

    #[test]
    fn test_fnv1a_64_reference_vectors() {
        assert_eq!(fnv1a_64(b""), 0xcbf29ce484222325);
        assert_eq!(fnv1a_64(b"a"), 0xaf63dc4c8601ec8c);
        assert_eq!(fnv1a_64(b"foobar"), 0x85944171f73967e8);
    }

    #[test]
    fn test_content_hash_is_a_fixed_function_of_the_scene() {
        assert_eq!(scene([0.0, 0.0, 3.0]).content_hash().unwrap(), "cd4ffeb69844f760");
    }

    #[test]
    fn test_content_hash_survives_serialization_and_detects_changes() {
        let original = scene([0.0, 0.0, 3.0]);
        let restored = Scene::from_json(&original.to_json().unwrap()).unwrap();
        assert_eq!(restored.content_hash().unwrap(), original.content_hash().unwrap());
        assert_ne!(
            scene([0.0, 0.0, 3.5]).content_hash().unwrap(),
            original.content_hash().unwrap()
        );
    }
}
