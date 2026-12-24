//! Marching Cubes algorithm for isosurface extraction.
//!
//! Converts a regular 3D scalar volume into a triangle mesh.
//! This is a pure geometry generation step, deterministic and reproducible.

use crate::geometry::Mesh;
use serde::{Deserialize, Serialize};

/// A regular 3D scalar volume.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Volume {
    /// Scalar values stored in row-major order: values[x + y*nx + z*nx*ny]
    pub values: Vec<f32>,
    /// Dimensions (nx, ny, nz).
    pub dimensions: [usize; 3],
    /// Grid spacing (dx, dy, dz).
    pub spacing: [f32; 3],
    /// World-space origin of voxel [0,0,0].
    pub origin: [f32; 3],
}

impl Volume {
    /// Create a new volume from a 3D array of values.
    pub fn new(values: Vec<f32>, dimensions: [usize; 3], spacing: [f32; 3], origin: [f32; 3]) -> Self {
        assert_eq!(
            values.len(),
            dimensions[0] * dimensions[1] * dimensions[2],
            "Volume values length must match dimensions"
        );
        Self {
            values,
            dimensions,
            spacing,
            origin,
        }
    }

    /// Get the scalar value at grid coordinates (x, y, z).
    #[inline]
    pub fn get(&self, x: usize, y: usize, z: usize) -> f32 {
        let [nx, ny, _nz] = self.dimensions;
        self.values[x + y * nx + z * nx * ny]
    }

    /// Get the world-space position for grid coordinates (x, y, z).
    #[inline]
    pub fn grid_to_world(&self, x: usize, y: usize, z: usize) -> [f32; 3] {
        [
            self.origin[0] + x as f32 * self.spacing[0],
            self.origin[1] + y as f32 * self.spacing[1],
            self.origin[2] + z as f32 * self.spacing[2],
        ]
    }

    /// Compute gradient at grid position using central differences.
    fn gradient(&self, x: usize, y: usize, z: usize) -> [f32; 3] {
        let [nx, ny, nz] = self.dimensions;

        let dx = if x > 0 && x < nx - 1 {
            (self.get(x + 1, y, z) - self.get(x - 1, y, z)) / (2.0 * self.spacing[0])
        } else if x == 0 {
            (self.get(x + 1, y, z) - self.get(x, y, z)) / self.spacing[0]
        } else {
            (self.get(x, y, z) - self.get(x - 1, y, z)) / self.spacing[0]
        };

        let dy = if y > 0 && y < ny - 1 {
            (self.get(x, y + 1, z) - self.get(x, y - 1, z)) / (2.0 * self.spacing[1])
        } else if y == 0 {
            (self.get(x, y + 1, z) - self.get(x, y, z)) / self.spacing[1]
        } else {
            (self.get(x, y, z) - self.get(x, y - 1, z)) / self.spacing[1]
        };

        let dz = if z > 0 && z < nz - 1 {
            (self.get(x, y, z + 1) - self.get(x, y, z - 1)) / (2.0 * self.spacing[2])
        } else if z == 0 {
            (self.get(x, y, z + 1) - self.get(x, y, z)) / self.spacing[2]
        } else {
            (self.get(x, y, z) - self.get(x, y, z - 1)) / self.spacing[2]
        };

        [dx, dy, dz]
    }
}

/// Extract an isosurface from a volume using the Marching Cubes algorithm.
///
/// Returns a `Mesh` with positions, indices, and gradient-based normals.
/// The mesh has no material_id assigned; the caller must set one before rendering.
///
/// # Orientation
///
/// Normals are the normalized negative gradient, and triangles are wound
/// counter-clockwise seen from the side the normals point to. The front of
/// the surface therefore faces lower values: it points outward for fields
/// that are higher inside the object, such as a density. The renderer culls
/// back faces, so for fields that are lower inside, such as a signed
/// distance, turn the mesh around with [`Mesh::flipped`]:
///
/// ```
/// use frustum_core::{marching_cubes, Volume};
///
/// // Signed distance to the plane x = 0.5, negative for smaller x
/// let sdf = Volume::new(
///     vec![-0.5, 0.5, -0.5, 0.5, -0.5, 0.5, -0.5, 0.5],
///     [2, 2, 2],
///     [1.0; 3],
///     [0.0; 3],
/// );
/// let mesh = marching_cubes(&sdf, 0.0).flipped();
/// assert_eq!(mesh.normals.unwrap()[..3], [1.0, 0.0, 0.0]);
/// ```
pub fn marching_cubes(volume: &Volume, iso_value: f32) -> Mesh {
    let [nx, ny, nz] = volume.dimensions;

    // Validate dimensions
    if nx < 2 || ny < 2 || nz < 2 {
        return Mesh::new(vec![], vec![]);
    }

    let mut positions: Vec<f32> = Vec::new();
    let mut normals: Vec<f32> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();

    // Edge-to-vertex cache: maps (cell_index, edge_index) -> vertex_index
    // This avoids duplicate vertices on shared edges
    let mut edge_cache: std::collections::HashMap<(usize, usize), u32> = std::collections::HashMap::new();

    // Process each cell (cube)
    for z in 0..(nz - 1) {
        for y in 0..(ny - 1) {
            for x in 0..(nx - 1) {
                let _cell_index = x + y * (nx - 1) + z * (nx - 1) * (ny - 1);

                // Get the 8 corner values
                let v = [
                    volume.get(x, y, z),
                    volume.get(x + 1, y, z),
                    volume.get(x + 1, y + 1, z),
                    volume.get(x, y + 1, z),
                    volume.get(x, y, z + 1),
                    volume.get(x + 1, y, z + 1),
                    volume.get(x + 1, y + 1, z + 1),
                    volume.get(x, y + 1, z + 1),
                ];

                // Calculate cube index (which corners are inside the isosurface)
                let mut cube_index = 0u8;
                for i in 0..8 {
                    if v[i] < iso_value {
                        cube_index |= 1 << i;
                    }
                }

                // Skip if entirely inside or outside
                if cube_index == 0 || cube_index == 255 {
                    continue;
                }

                // Get the edges that are intersected
                let edge_flags = EDGE_TABLE[cube_index as usize];
                if edge_flags == 0 {
                    continue;
                }

                // Corner positions
                let p = [
                    volume.grid_to_world(x, y, z),
                    volume.grid_to_world(x + 1, y, z),
                    volume.grid_to_world(x + 1, y + 1, z),
                    volume.grid_to_world(x, y + 1, z),
                    volume.grid_to_world(x, y, z + 1),
                    volume.grid_to_world(x + 1, y, z + 1),
                    volume.grid_to_world(x + 1, y + 1, z + 1),
                    volume.grid_to_world(x, y + 1, z + 1),
                ];

                // Corner gradients for normal interpolation
                let g = [
                    volume.gradient(x, y, z),
                    volume.gradient(x + 1, y, z),
                    volume.gradient(x + 1, y + 1, z),
                    volume.gradient(x, y + 1, z),
                    volume.gradient(x, y, z + 1),
                    volume.gradient(x + 1, y, z + 1),
                    volume.gradient(x + 1, y + 1, z + 1),
                    volume.gradient(x, y + 1, z + 1),
                ];

                // Find or create vertices for intersected edges
                let mut edge_vertices = [u32::MAX; 12];
                for edge in 0..12 {
                    if edge_flags & (1 << edge) != 0 {
                        let (c0, c1) = EDGE_CORNERS[edge];

                        // Check cache first
                        let cache_key = edge_cache_key(x, y, z, edge, nx, ny);
                        if let Some(&vertex_idx) = edge_cache.get(&cache_key) {
                            edge_vertices[edge] = vertex_idx;
                        } else {
                            // Interpolate vertex position
                            let t = if (v[c1] - v[c0]).abs() > 1e-10 {
                                (iso_value - v[c0]) / (v[c1] - v[c0])
                            } else {
                                0.5
                            };

                            let pos = [
                                p[c0][0] + t * (p[c1][0] - p[c0][0]),
                                p[c0][1] + t * (p[c1][1] - p[c0][1]),
                                p[c0][2] + t * (p[c1][2] - p[c0][2]),
                            ];

                            // Interpolate normal (negative gradient)
                            let mut normal = [
                                -(g[c0][0] + t * (g[c1][0] - g[c0][0])),
                                -(g[c0][1] + t * (g[c1][1] - g[c0][1])),
                                -(g[c0][2] + t * (g[c1][2] - g[c0][2])),
                            ];

                            // Normalize
                            let len = (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]).sqrt();
                            if len > 1e-10 {
                                normal[0] /= len;
                                normal[1] /= len;
                                normal[2] /= len;
                            }

                            let vertex_idx = (positions.len() / 3) as u32;
                            positions.extend_from_slice(&pos);
                            normals.extend_from_slice(&normal);

                            edge_cache.insert(cache_key, vertex_idx);
                            edge_vertices[edge] = vertex_idx;
                        }
                    }
                }

                // Generate triangles
                let tri_table = &TRI_TABLE[cube_index as usize];
                let mut i = 0;
                while tri_table[i] != -1 {
                    indices.push(edge_vertices[tri_table[i] as usize]);
                    indices.push(edge_vertices[tri_table[i + 1] as usize]);
                    indices.push(edge_vertices[tri_table[i + 2] as usize]);
                    i += 3;
                }
            }
        }
    }

    Mesh::new(positions, indices).with_normals(normals)
}

/// Generate a unique cache key for an edge.
/// Edges are shared between cells, so we need to canonicalize the key.
fn edge_cache_key(x: usize, y: usize, z: usize, edge: usize, nx: usize, ny: usize) -> (usize, usize) {
    // Map edge to its canonical cell and local edge index
    // Edges 0-3 are on the bottom face (z), 4-7 on the top face (z+1), 8-11 are vertical
    let (cx, cy, cz, local_edge) = match edge {
        0 => (x, y, z, 0),     // Bottom edge along X at (x, y, z)
        1 => (x + 1, y, z, 3), // Right edge along Y
        2 => (x, y + 1, z, 0), // Top edge along X
        3 => (x, y, z, 3),     // Left edge along Y
        4 => (x, y, z + 1, 0), // Same as 0 but at z+1
        5 => (x + 1, y, z + 1, 3),
        6 => (x, y + 1, z + 1, 0),
        7 => (x, y, z + 1, 3),
        8 => (x, y, z, 8),     // Vertical edges
        9 => (x + 1, y, z, 8),
        10 => (x + 1, y + 1, z, 8),
        11 => (x, y + 1, z, 8),
        _ => unreachable!(),
    };

    let cell_idx = cx + cy * nx + cz * nx * ny;
    (cell_idx, local_edge)
}

/// Edge endpoints: EDGE_CORNERS[edge] = (corner0, corner1)
const EDGE_CORNERS: [(usize, usize); 12] = [
    (0, 1), (1, 2), (2, 3), (3, 0), // Bottom face
    (4, 5), (5, 6), (6, 7), (7, 4), // Top face
    (0, 4), (1, 5), (2, 6), (3, 7), // Vertical edges
];

/// Edge table: for each of 256 cube configurations, which edges are intersected
const EDGE_TABLE: [u16; 256] = [
    0x000, 0x109, 0x203, 0x30a, 0x406, 0x50f, 0x605, 0x70c,
    0x80c, 0x905, 0xa0f, 0xb06, 0xc0a, 0xd03, 0xe09, 0xf00,
    0x190, 0x099, 0x393, 0x29a, 0x596, 0x49f, 0x795, 0x69c,
    0x99c, 0x895, 0xb9f, 0xa96, 0xd9a, 0xc93, 0xf99, 0xe90,
    0x230, 0x339, 0x033, 0x13a, 0x636, 0x73f, 0x435, 0x53c,
    0xa3c, 0xb35, 0x83f, 0x936, 0xe3a, 0xf33, 0xc39, 0xd30,
    0x3a0, 0x2a9, 0x1a3, 0x0aa, 0x7a6, 0x6af, 0x5a5, 0x4ac,
    0xbac, 0xaa5, 0x9af, 0x8a6, 0xfaa, 0xea3, 0xda9, 0xca0,
    0x460, 0x569, 0x663, 0x76a, 0x066, 0x16f, 0x265, 0x36c,
    0xc6c, 0xd65, 0xe6f, 0xf66, 0x86a, 0x963, 0xa69, 0xb60,
    0x5f0, 0x4f9, 0x7f3, 0x6fa, 0x1f6, 0x0ff, 0x3f5, 0x2fc,
    0xdfc, 0xcf5, 0xfff, 0xef6, 0x9fa, 0x8f3, 0xbf9, 0xaf0,
    0x650, 0x759, 0x453, 0x55a, 0x256, 0x35f, 0x055, 0x15c,
    0xe5c, 0xf55, 0xc5f, 0xd56, 0xa5a, 0xb53, 0x859, 0x950,
    0x7c0, 0x6c9, 0x5c3, 0x4ca, 0x3c6, 0x2cf, 0x1c5, 0x0cc,
    0xfcc, 0xec5, 0xdcf, 0xcc6, 0xbca, 0xac3, 0x9c9, 0x8c0,
    0x8c0, 0x9c9, 0xac3, 0xbca, 0xcc6, 0xdcf, 0xec5, 0xfcc,
    0x0cc, 0x1c5, 0x2cf, 0x3c6, 0x4ca, 0x5c3, 0x6c9, 0x7c0,
    0x950, 0x859, 0xb53, 0xa5a, 0xd56, 0xc5f, 0xf55, 0xe5c,
    0x15c, 0x055, 0x35f, 0x256, 0x55a, 0x453, 0x759, 0x650,
    0xaf0, 0xbf9, 0x8f3, 0x9fa, 0xef6, 0xfff, 0xcf5, 0xdfc,
    0x2fc, 0x3f5, 0x0ff, 0x1f6, 0x6fa, 0x7f3, 0x4f9, 0x5f0,
    0xb60, 0xa69, 0x963, 0x86a, 0xf66, 0xe6f, 0xd65, 0xc6c,
    0x36c, 0x265, 0x16f, 0x066, 0x76a, 0x663, 0x569, 0x460,
    0xca0, 0xda9, 0xea3, 0xfaa, 0x8a6, 0x9af, 0xaa5, 0xbac,
    0x4ac, 0x5a5, 0x6af, 0x7a6, 0x0aa, 0x1a3, 0x2a9, 0x3a0,
    0xd30, 0xc39, 0xf33, 0xe3a, 0x936, 0x83f, 0xb35, 0xa3c,
    0x53c, 0x435, 0x73f, 0x636, 0x13a, 0x033, 0x339, 0x230,
    0xe90, 0xf99, 0xc93, 0xd9a, 0xa96, 0xb9f, 0x895, 0x99c,
    0x69c, 0x795, 0x49f, 0x596, 0x29a, 0x393, 0x099, 0x190,
    0xf00, 0xe09, 0xd03, 0xc0a, 0xb06, 0xa0f, 0x905, 0x80c,
    0x70c, 0x605, 0x50f, 0x406, 0x30a, 0x203, 0x109, 0x000,
];

/// Triangle table: for each of 256 cube configurations, list of edge indices forming triangles
/// -1 terminates the list
const TRI_TABLE: [[i8; 16]; 256] = [
    [-1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [0, 8, 3, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [0, 1, 9, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [1, 8, 3, 9, 8, 1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [1, 2, 10, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [0, 8, 3, 1, 2, 10, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [9, 2, 10, 0, 2, 9, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [2, 8, 3, 2, 10, 8, 10, 9, 8, -1, -1, -1, -1, -1, -1, -1],
    [3, 11, 2, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [0, 11, 2, 8, 11, 0, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [1, 9, 0, 2, 3, 11, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [1, 11, 2, 1, 9, 11, 9, 8, 11, -1, -1, -1, -1, -1, -1, -1],
    [3, 10, 1, 11, 10, 3, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [0, 10, 1, 0, 8, 10, 8, 11, 10, -1, -1, -1, -1, -1, -1, -1],
    [3, 9, 0, 3, 11, 9, 11, 10, 9, -1, -1, -1, -1, -1, -1, -1],
    [9, 8, 10, 10, 8, 11, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [4, 7, 8, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [4, 3, 0, 7, 3, 4, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [0, 1, 9, 8, 4, 7, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [4, 1, 9, 4, 7, 1, 7, 3, 1, -1, -1, -1, -1, -1, -1, -1],
    [1, 2, 10, 8, 4, 7, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [3, 4, 7, 3, 0, 4, 1, 2, 10, -1, -1, -1, -1, -1, -1, -1],
    [9, 2, 10, 9, 0, 2, 8, 4, 7, -1, -1, -1, -1, -1, -1, -1],
    [2, 10, 9, 2, 9, 7, 2, 7, 3, 7, 9, 4, -1, -1, -1, -1],
    [8, 4, 7, 3, 11, 2, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [11, 4, 7, 11, 2, 4, 2, 0, 4, -1, -1, -1, -1, -1, -1, -1],
    [9, 0, 1, 8, 4, 7, 2, 3, 11, -1, -1, -1, -1, -1, -1, -1],
    [4, 7, 11, 9, 4, 11, 9, 11, 2, 9, 2, 1, -1, -1, -1, -1],
    [3, 10, 1, 3, 11, 10, 7, 8, 4, -1, -1, -1, -1, -1, -1, -1],
    [1, 11, 10, 1, 4, 11, 1, 0, 4, 7, 11, 4, -1, -1, -1, -1],
    [4, 7, 8, 9, 0, 11, 9, 11, 10, 11, 0, 3, -1, -1, -1, -1],
    [4, 7, 11, 4, 11, 9, 9, 11, 10, -1, -1, -1, -1, -1, -1, -1],
    [9, 5, 4, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [9, 5, 4, 0, 8, 3, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [0, 5, 4, 1, 5, 0, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [8, 5, 4, 8, 3, 5, 3, 1, 5, -1, -1, -1, -1, -1, -1, -1],
    [1, 2, 10, 9, 5, 4, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [3, 0, 8, 1, 2, 10, 4, 9, 5, -1, -1, -1, -1, -1, -1, -1],
    [5, 2, 10, 5, 4, 2, 4, 0, 2, -1, -1, -1, -1, -1, -1, -1],
    [2, 10, 5, 3, 2, 5, 3, 5, 4, 3, 4, 8, -1, -1, -1, -1],
    [9, 5, 4, 2, 3, 11, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [0, 11, 2, 0, 8, 11, 4, 9, 5, -1, -1, -1, -1, -1, -1, -1],
    [0, 5, 4, 0, 1, 5, 2, 3, 11, -1, -1, -1, -1, -1, -1, -1],
    [2, 1, 5, 2, 5, 8, 2, 8, 11, 4, 8, 5, -1, -1, -1, -1],
    [10, 3, 11, 10, 1, 3, 9, 5, 4, -1, -1, -1, -1, -1, -1, -1],
    [4, 9, 5, 0, 8, 1, 8, 10, 1, 8, 11, 10, -1, -1, -1, -1],
    [5, 4, 0, 5, 0, 11, 5, 11, 10, 11, 0, 3, -1, -1, -1, -1],
    [5, 4, 8, 5, 8, 10, 10, 8, 11, -1, -1, -1, -1, -1, -1, -1],
    [9, 7, 8, 5, 7, 9, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [9, 3, 0, 9, 5, 3, 5, 7, 3, -1, -1, -1, -1, -1, -1, -1],
    [0, 7, 8, 0, 1, 7, 1, 5, 7, -1, -1, -1, -1, -1, -1, -1],
    [1, 5, 3, 3, 5, 7, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [9, 7, 8, 9, 5, 7, 10, 1, 2, -1, -1, -1, -1, -1, -1, -1],
    [10, 1, 2, 9, 5, 0, 5, 3, 0, 5, 7, 3, -1, -1, -1, -1],
    [8, 0, 2, 8, 2, 5, 8, 5, 7, 10, 5, 2, -1, -1, -1, -1],
    [2, 10, 5, 2, 5, 3, 3, 5, 7, -1, -1, -1, -1, -1, -1, -1],
    [7, 9, 5, 7, 8, 9, 3, 11, 2, -1, -1, -1, -1, -1, -1, -1],
    [9, 5, 7, 9, 7, 2, 9, 2, 0, 2, 7, 11, -1, -1, -1, -1],
    [2, 3, 11, 0, 1, 8, 1, 7, 8, 1, 5, 7, -1, -1, -1, -1],
    [11, 2, 1, 11, 1, 7, 7, 1, 5, -1, -1, -1, -1, -1, -1, -1],
    [9, 5, 8, 8, 5, 7, 10, 1, 3, 10, 3, 11, -1, -1, -1, -1],
    [5, 7, 0, 5, 0, 9, 7, 11, 0, 1, 0, 10, 11, 10, 0, -1],
    [11, 10, 0, 11, 0, 3, 10, 5, 0, 8, 0, 7, 5, 7, 0, -1],
    [11, 10, 5, 7, 11, 5, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [10, 6, 5, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [0, 8, 3, 5, 10, 6, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [9, 0, 1, 5, 10, 6, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [1, 8, 3, 1, 9, 8, 5, 10, 6, -1, -1, -1, -1, -1, -1, -1],
    [1, 6, 5, 2, 6, 1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [1, 6, 5, 1, 2, 6, 3, 0, 8, -1, -1, -1, -1, -1, -1, -1],
    [9, 6, 5, 9, 0, 6, 0, 2, 6, -1, -1, -1, -1, -1, -1, -1],
    [5, 9, 8, 5, 8, 2, 5, 2, 6, 3, 2, 8, -1, -1, -1, -1],
    [2, 3, 11, 10, 6, 5, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [11, 0, 8, 11, 2, 0, 10, 6, 5, -1, -1, -1, -1, -1, -1, -1],
    [0, 1, 9, 2, 3, 11, 5, 10, 6, -1, -1, -1, -1, -1, -1, -1],
    [5, 10, 6, 1, 9, 2, 9, 11, 2, 9, 8, 11, -1, -1, -1, -1],
    [6, 3, 11, 6, 5, 3, 5, 1, 3, -1, -1, -1, -1, -1, -1, -1],
    [0, 8, 11, 0, 11, 5, 0, 5, 1, 5, 11, 6, -1, -1, -1, -1],
    [3, 11, 6, 0, 3, 6, 0, 6, 5, 0, 5, 9, -1, -1, -1, -1],
    [6, 5, 9, 6, 9, 11, 11, 9, 8, -1, -1, -1, -1, -1, -1, -1],
    [5, 10, 6, 4, 7, 8, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [4, 3, 0, 4, 7, 3, 6, 5, 10, -1, -1, -1, -1, -1, -1, -1],
    [1, 9, 0, 5, 10, 6, 8, 4, 7, -1, -1, -1, -1, -1, -1, -1],
    [10, 6, 5, 1, 9, 7, 1, 7, 3, 7, 9, 4, -1, -1, -1, -1],
    [6, 1, 2, 6, 5, 1, 4, 7, 8, -1, -1, -1, -1, -1, -1, -1],
    [1, 2, 5, 5, 2, 6, 3, 0, 4, 3, 4, 7, -1, -1, -1, -1],
    [8, 4, 7, 9, 0, 5, 0, 6, 5, 0, 2, 6, -1, -1, -1, -1],
    [7, 3, 9, 7, 9, 4, 3, 2, 9, 5, 9, 6, 2, 6, 9, -1],
    [3, 11, 2, 7, 8, 4, 10, 6, 5, -1, -1, -1, -1, -1, -1, -1],
    [5, 10, 6, 4, 7, 2, 4, 2, 0, 2, 7, 11, -1, -1, -1, -1],
    [0, 1, 9, 4, 7, 8, 2, 3, 11, 5, 10, 6, -1, -1, -1, -1],
    [9, 2, 1, 9, 11, 2, 9, 4, 11, 7, 11, 4, 5, 10, 6, -1],
    [8, 4, 7, 3, 11, 5, 3, 5, 1, 5, 11, 6, -1, -1, -1, -1],
    [5, 1, 11, 5, 11, 6, 1, 0, 11, 7, 11, 4, 0, 4, 11, -1],
    [0, 5, 9, 0, 6, 5, 0, 3, 6, 11, 6, 3, 8, 4, 7, -1],
    [6, 5, 9, 6, 9, 11, 4, 7, 9, 7, 11, 9, -1, -1, -1, -1],
    [10, 4, 9, 6, 4, 10, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [4, 10, 6, 4, 9, 10, 0, 8, 3, -1, -1, -1, -1, -1, -1, -1],
    [10, 0, 1, 10, 6, 0, 6, 4, 0, -1, -1, -1, -1, -1, -1, -1],
    [8, 3, 1, 8, 1, 6, 8, 6, 4, 6, 1, 10, -1, -1, -1, -1],
    [1, 4, 9, 1, 2, 4, 2, 6, 4, -1, -1, -1, -1, -1, -1, -1],
    [3, 0, 8, 1, 2, 9, 2, 4, 9, 2, 6, 4, -1, -1, -1, -1],
    [0, 2, 4, 4, 2, 6, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [8, 3, 2, 8, 2, 4, 4, 2, 6, -1, -1, -1, -1, -1, -1, -1],
    [10, 4, 9, 10, 6, 4, 11, 2, 3, -1, -1, -1, -1, -1, -1, -1],
    [0, 8, 2, 2, 8, 11, 4, 9, 10, 4, 10, 6, -1, -1, -1, -1],
    [3, 11, 2, 0, 1, 6, 0, 6, 4, 6, 1, 10, -1, -1, -1, -1],
    [6, 4, 1, 6, 1, 10, 4, 8, 1, 2, 1, 11, 8, 11, 1, -1],
    [9, 6, 4, 9, 3, 6, 9, 1, 3, 11, 6, 3, -1, -1, -1, -1],
    [8, 11, 1, 8, 1, 0, 11, 6, 1, 9, 1, 4, 6, 4, 1, -1],
    [3, 11, 6, 3, 6, 0, 0, 6, 4, -1, -1, -1, -1, -1, -1, -1],
    [6, 4, 8, 11, 6, 8, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [7, 10, 6, 7, 8, 10, 8, 9, 10, -1, -1, -1, -1, -1, -1, -1],
    [0, 7, 3, 0, 10, 7, 0, 9, 10, 6, 7, 10, -1, -1, -1, -1],
    [10, 6, 7, 1, 10, 7, 1, 7, 8, 1, 8, 0, -1, -1, -1, -1],
    [10, 6, 7, 10, 7, 1, 1, 7, 3, -1, -1, -1, -1, -1, -1, -1],
    [1, 2, 6, 1, 6, 8, 1, 8, 9, 8, 6, 7, -1, -1, -1, -1],
    [2, 6, 9, 2, 9, 1, 6, 7, 9, 0, 9, 3, 7, 3, 9, -1],
    [7, 8, 0, 7, 0, 6, 6, 0, 2, -1, -1, -1, -1, -1, -1, -1],
    [7, 3, 2, 6, 7, 2, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [2, 3, 11, 10, 6, 8, 10, 8, 9, 8, 6, 7, -1, -1, -1, -1],
    [2, 0, 7, 2, 7, 11, 0, 9, 7, 6, 7, 10, 9, 10, 7, -1],
    [1, 8, 0, 1, 7, 8, 1, 10, 7, 6, 7, 10, 2, 3, 11, -1],
    [11, 2, 1, 11, 1, 7, 10, 6, 1, 6, 7, 1, -1, -1, -1, -1],
    [8, 9, 6, 8, 6, 7, 9, 1, 6, 11, 6, 3, 1, 3, 6, -1],
    [0, 9, 1, 11, 6, 7, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [7, 8, 0, 7, 0, 6, 3, 11, 0, 11, 6, 0, -1, -1, -1, -1],
    [7, 11, 6, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [7, 6, 11, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [3, 0, 8, 11, 7, 6, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [0, 1, 9, 11, 7, 6, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [8, 1, 9, 8, 3, 1, 11, 7, 6, -1, -1, -1, -1, -1, -1, -1],
    [10, 1, 2, 6, 11, 7, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [1, 2, 10, 3, 0, 8, 6, 11, 7, -1, -1, -1, -1, -1, -1, -1],
    [2, 9, 0, 2, 10, 9, 6, 11, 7, -1, -1, -1, -1, -1, -1, -1],
    [6, 11, 7, 2, 10, 3, 10, 8, 3, 10, 9, 8, -1, -1, -1, -1],
    [7, 2, 3, 6, 2, 7, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [7, 0, 8, 7, 6, 0, 6, 2, 0, -1, -1, -1, -1, -1, -1, -1],
    [2, 7, 6, 2, 3, 7, 0, 1, 9, -1, -1, -1, -1, -1, -1, -1],
    [1, 6, 2, 1, 8, 6, 1, 9, 8, 8, 7, 6, -1, -1, -1, -1],
    [10, 7, 6, 10, 1, 7, 1, 3, 7, -1, -1, -1, -1, -1, -1, -1],
    [10, 7, 6, 1, 7, 10, 1, 8, 7, 1, 0, 8, -1, -1, -1, -1],
    [0, 3, 7, 0, 7, 10, 0, 10, 9, 6, 10, 7, -1, -1, -1, -1],
    [7, 6, 10, 7, 10, 8, 8, 10, 9, -1, -1, -1, -1, -1, -1, -1],
    [6, 8, 4, 11, 8, 6, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [3, 6, 11, 3, 0, 6, 0, 4, 6, -1, -1, -1, -1, -1, -1, -1],
    [8, 6, 11, 8, 4, 6, 9, 0, 1, -1, -1, -1, -1, -1, -1, -1],
    [9, 4, 6, 9, 6, 3, 9, 3, 1, 11, 3, 6, -1, -1, -1, -1],
    [6, 8, 4, 6, 11, 8, 2, 10, 1, -1, -1, -1, -1, -1, -1, -1],
    [1, 2, 10, 3, 0, 11, 0, 6, 11, 0, 4, 6, -1, -1, -1, -1],
    [4, 11, 8, 4, 6, 11, 0, 2, 9, 2, 10, 9, -1, -1, -1, -1],
    [10, 9, 3, 10, 3, 2, 9, 4, 3, 11, 3, 6, 4, 6, 3, -1],
    [8, 2, 3, 8, 4, 2, 4, 6, 2, -1, -1, -1, -1, -1, -1, -1],
    [0, 4, 2, 4, 6, 2, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [1, 9, 0, 2, 3, 4, 2, 4, 6, 4, 3, 8, -1, -1, -1, -1],
    [1, 9, 4, 1, 4, 2, 2, 4, 6, -1, -1, -1, -1, -1, -1, -1],
    [8, 1, 3, 8, 6, 1, 8, 4, 6, 6, 10, 1, -1, -1, -1, -1],
    [10, 1, 0, 10, 0, 6, 6, 0, 4, -1, -1, -1, -1, -1, -1, -1],
    [4, 6, 3, 4, 3, 8, 6, 10, 3, 0, 3, 9, 10, 9, 3, -1],
    [10, 9, 4, 6, 10, 4, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [4, 9, 5, 7, 6, 11, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [0, 8, 3, 4, 9, 5, 11, 7, 6, -1, -1, -1, -1, -1, -1, -1],
    [5, 0, 1, 5, 4, 0, 7, 6, 11, -1, -1, -1, -1, -1, -1, -1],
    [11, 7, 6, 8, 3, 4, 3, 5, 4, 3, 1, 5, -1, -1, -1, -1],
    [9, 5, 4, 10, 1, 2, 7, 6, 11, -1, -1, -1, -1, -1, -1, -1],
    [6, 11, 7, 1, 2, 10, 0, 8, 3, 4, 9, 5, -1, -1, -1, -1],
    [7, 6, 11, 5, 4, 10, 4, 2, 10, 4, 0, 2, -1, -1, -1, -1],
    [3, 4, 8, 3, 5, 4, 3, 2, 5, 10, 5, 2, 11, 7, 6, -1],
    [7, 2, 3, 7, 6, 2, 5, 4, 9, -1, -1, -1, -1, -1, -1, -1],
    [9, 5, 4, 0, 8, 6, 0, 6, 2, 6, 8, 7, -1, -1, -1, -1],
    [3, 6, 2, 3, 7, 6, 1, 5, 0, 5, 4, 0, -1, -1, -1, -1],
    [6, 2, 8, 6, 8, 7, 2, 1, 8, 4, 8, 5, 1, 5, 8, -1],
    [9, 5, 4, 10, 1, 6, 1, 7, 6, 1, 3, 7, -1, -1, -1, -1],
    [1, 6, 10, 1, 7, 6, 1, 0, 7, 8, 7, 0, 9, 5, 4, -1],
    [4, 0, 10, 4, 10, 5, 0, 3, 10, 6, 10, 7, 3, 7, 10, -1],
    [7, 6, 10, 7, 10, 8, 5, 4, 10, 4, 8, 10, -1, -1, -1, -1],
    [6, 9, 5, 6, 11, 9, 11, 8, 9, -1, -1, -1, -1, -1, -1, -1],
    [3, 6, 11, 0, 6, 3, 0, 5, 6, 0, 9, 5, -1, -1, -1, -1],
    [0, 11, 8, 0, 5, 11, 0, 1, 5, 5, 6, 11, -1, -1, -1, -1],
    [6, 11, 3, 6, 3, 5, 5, 3, 1, -1, -1, -1, -1, -1, -1, -1],
    [1, 2, 10, 9, 5, 11, 9, 11, 8, 11, 5, 6, -1, -1, -1, -1],
    [0, 11, 3, 0, 6, 11, 0, 9, 6, 5, 6, 9, 1, 2, 10, -1],
    [11, 8, 5, 11, 5, 6, 8, 0, 5, 10, 5, 2, 0, 2, 5, -1],
    [6, 11, 3, 6, 3, 5, 2, 10, 3, 10, 5, 3, -1, -1, -1, -1],
    [5, 8, 9, 5, 2, 8, 5, 6, 2, 3, 8, 2, -1, -1, -1, -1],
    [9, 5, 6, 9, 6, 0, 0, 6, 2, -1, -1, -1, -1, -1, -1, -1],
    [1, 5, 8, 1, 8, 0, 5, 6, 8, 3, 8, 2, 6, 2, 8, -1],
    [1, 5, 6, 2, 1, 6, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [1, 3, 6, 1, 6, 10, 3, 8, 6, 5, 6, 9, 8, 9, 6, -1],
    [10, 1, 0, 10, 0, 6, 9, 5, 0, 5, 6, 0, -1, -1, -1, -1],
    [0, 3, 8, 5, 6, 10, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [10, 5, 6, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [11, 5, 10, 7, 5, 11, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [11, 5, 10, 11, 7, 5, 8, 3, 0, -1, -1, -1, -1, -1, -1, -1],
    [5, 11, 7, 5, 10, 11, 1, 9, 0, -1, -1, -1, -1, -1, -1, -1],
    [10, 7, 5, 10, 11, 7, 9, 8, 1, 8, 3, 1, -1, -1, -1, -1],
    [11, 1, 2, 11, 7, 1, 7, 5, 1, -1, -1, -1, -1, -1, -1, -1],
    [0, 8, 3, 1, 2, 7, 1, 7, 5, 7, 2, 11, -1, -1, -1, -1],
    [9, 7, 5, 9, 2, 7, 9, 0, 2, 2, 11, 7, -1, -1, -1, -1],
    [7, 5, 2, 7, 2, 11, 5, 9, 2, 3, 2, 8, 9, 8, 2, -1],
    [2, 5, 10, 2, 3, 5, 3, 7, 5, -1, -1, -1, -1, -1, -1, -1],
    [8, 2, 0, 8, 5, 2, 8, 7, 5, 10, 2, 5, -1, -1, -1, -1],
    [9, 0, 1, 5, 10, 3, 5, 3, 7, 3, 10, 2, -1, -1, -1, -1],
    [9, 8, 2, 9, 2, 1, 8, 7, 2, 10, 2, 5, 7, 5, 2, -1],
    [1, 3, 5, 3, 7, 5, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [0, 8, 7, 0, 7, 1, 1, 7, 5, -1, -1, -1, -1, -1, -1, -1],
    [9, 0, 3, 9, 3, 5, 5, 3, 7, -1, -1, -1, -1, -1, -1, -1],
    [9, 8, 7, 5, 9, 7, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [5, 8, 4, 5, 10, 8, 10, 11, 8, -1, -1, -1, -1, -1, -1, -1],
    [5, 0, 4, 5, 11, 0, 5, 10, 11, 11, 3, 0, -1, -1, -1, -1],
    [0, 1, 9, 8, 4, 10, 8, 10, 11, 10, 4, 5, -1, -1, -1, -1],
    [10, 11, 4, 10, 4, 5, 11, 3, 4, 9, 4, 1, 3, 1, 4, -1],
    [2, 5, 1, 2, 8, 5, 2, 11, 8, 4, 5, 8, -1, -1, -1, -1],
    [0, 4, 11, 0, 11, 3, 4, 5, 11, 2, 11, 1, 5, 1, 11, -1],
    [0, 2, 5, 0, 5, 9, 2, 11, 5, 4, 5, 8, 11, 8, 5, -1],
    [9, 4, 5, 2, 11, 3, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [2, 5, 10, 3, 5, 2, 3, 4, 5, 3, 8, 4, -1, -1, -1, -1],
    [5, 10, 2, 5, 2, 4, 4, 2, 0, -1, -1, -1, -1, -1, -1, -1],
    [3, 10, 2, 3, 5, 10, 3, 8, 5, 4, 5, 8, 0, 1, 9, -1],
    [5, 10, 2, 5, 2, 4, 1, 9, 2, 9, 4, 2, -1, -1, -1, -1],
    [8, 4, 5, 8, 5, 3, 3, 5, 1, -1, -1, -1, -1, -1, -1, -1],
    [0, 4, 5, 1, 0, 5, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [8, 4, 5, 8, 5, 3, 9, 0, 5, 0, 3, 5, -1, -1, -1, -1],
    [9, 4, 5, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [4, 11, 7, 4, 9, 11, 9, 10, 11, -1, -1, -1, -1, -1, -1, -1],
    [0, 8, 3, 4, 9, 7, 9, 11, 7, 9, 10, 11, -1, -1, -1, -1],
    [1, 10, 11, 1, 11, 4, 1, 4, 0, 7, 4, 11, -1, -1, -1, -1],
    [3, 1, 4, 3, 4, 8, 1, 10, 4, 7, 4, 11, 10, 11, 4, -1],
    [4, 11, 7, 9, 11, 4, 9, 2, 11, 9, 1, 2, -1, -1, -1, -1],
    [9, 7, 4, 9, 11, 7, 9, 1, 11, 2, 11, 1, 0, 8, 3, -1],
    [11, 7, 4, 11, 4, 2, 2, 4, 0, -1, -1, -1, -1, -1, -1, -1],
    [11, 7, 4, 11, 4, 2, 8, 3, 4, 3, 2, 4, -1, -1, -1, -1],
    [2, 9, 10, 2, 7, 9, 2, 3, 7, 7, 4, 9, -1, -1, -1, -1],
    [9, 10, 7, 9, 7, 4, 10, 2, 7, 8, 7, 0, 2, 0, 7, -1],
    [3, 7, 10, 3, 10, 2, 7, 4, 10, 1, 10, 0, 4, 0, 10, -1],
    [1, 10, 2, 8, 7, 4, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [4, 9, 1, 4, 1, 7, 7, 1, 3, -1, -1, -1, -1, -1, -1, -1],
    [4, 9, 1, 4, 1, 7, 0, 8, 1, 8, 7, 1, -1, -1, -1, -1],
    [4, 0, 3, 7, 4, 3, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [4, 8, 7, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [9, 10, 8, 10, 11, 8, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [3, 0, 9, 3, 9, 11, 11, 9, 10, -1, -1, -1, -1, -1, -1, -1],
    [0, 1, 10, 0, 10, 8, 8, 10, 11, -1, -1, -1, -1, -1, -1, -1],
    [3, 1, 10, 11, 3, 10, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [1, 2, 11, 1, 11, 9, 9, 11, 8, -1, -1, -1, -1, -1, -1, -1],
    [3, 0, 9, 3, 9, 11, 1, 2, 9, 2, 11, 9, -1, -1, -1, -1],
    [0, 2, 11, 8, 0, 11, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [3, 2, 11, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [2, 3, 8, 2, 8, 10, 10, 8, 9, -1, -1, -1, -1, -1, -1, -1],
    [9, 10, 2, 0, 9, 2, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [2, 3, 8, 2, 8, 10, 0, 1, 8, 1, 10, 8, -1, -1, -1, -1],
    [1, 10, 2, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [1, 3, 8, 9, 1, 8, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [0, 9, 1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [0, 3, 8, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    [-1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1],
];

// =============================================================================
// Extension 4: Multi-Isovalue Extraction (from 009-extensions.md)
// =============================================================================

/// Result of multi-isovalue extraction: a mesh with its iso-value.
#[derive(Debug, Clone)]
pub struct IsoSurface {
    /// The iso-value used to extract this surface.
    pub iso_value: f32,
    /// The extracted mesh.
    pub mesh: Mesh,
}

/// Extract multiple isosurfaces from a single volume.
///
/// This is a convenience function that calls `marching_cubes` for each iso-value
/// and returns the results with their associated iso-values. Every surface
/// faces lower values, as described for [`marching_cubes`].
///
/// Use cases:
/// - Layered structures (e.g., nested shells)
/// - Threshold comparisons (e.g., probability levels)
/// - Contour visualization
pub fn marching_cubes_multi(volume: &Volume, iso_values: &[f32]) -> Vec<IsoSurface> {
    iso_values
        .iter()
        .map(|&iso_value| IsoSurface {
            iso_value,
            mesh: marching_cubes(volume, iso_value),
        })
        .collect()
}

// =============================================================================
// Extension 5: Derived Scalar Fields (from 009-extensions.md)
// =============================================================================

impl Volume {
    /// Compute gradient magnitude at each grid point.
    ///
    /// Returns a new volume where each value is the magnitude of the gradient
    /// at that position. Useful for edge detection and feature highlighting.
    pub fn gradient_magnitude(&self) -> Volume {
        let [nx, ny, nz] = self.dimensions;
        let mut values = Vec::with_capacity(nx * ny * nz);

        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    let [gx, gy, gz] = self.gradient(x, y, z);
                    let mag = (gx * gx + gy * gy + gz * gz).sqrt();
                    values.push(mag);
                }
            }
        }

        Volume {
            values,
            dimensions: self.dimensions,
            spacing: self.spacing,
            origin: self.origin,
        }
    }

    /// Compute Laplacian (divergence of gradient) at each grid point.
    ///
    /// Returns a new volume where each value is the Laplacian (sum of second
    /// partial derivatives). Useful for detecting edges and inflection points.
    pub fn laplacian(&self) -> Volume {
        let [nx, ny, nz] = self.dimensions;
        let mut values = Vec::with_capacity(nx * ny * nz);

        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    let lap = self.laplacian_at(x, y, z);
                    values.push(lap);
                }
            }
        }

        Volume {
            values,
            dimensions: self.dimensions,
            spacing: self.spacing,
            origin: self.origin,
        }
    }

    /// Compute Laplacian at a single grid point using central differences.
    fn laplacian_at(&self, x: usize, y: usize, z: usize) -> f32 {
        let [nx, ny, nz] = self.dimensions;
        let center = self.get(x, y, z);

        // Second derivative in x
        let d2x = if x > 0 && x < nx - 1 {
            (self.get(x + 1, y, z) - 2.0 * center + self.get(x - 1, y, z))
                / (self.spacing[0] * self.spacing[0])
        } else {
            0.0
        };

        // Second derivative in y
        let d2y = if y > 0 && y < ny - 1 {
            (self.get(x, y + 1, z) - 2.0 * center + self.get(x, y - 1, z))
                / (self.spacing[1] * self.spacing[1])
        } else {
            0.0
        };

        // Second derivative in z
        let d2z = if z > 0 && z < nz - 1 {
            (self.get(x, y, z + 1) - 2.0 * center + self.get(x, y, z - 1))
                / (self.spacing[2] * self.spacing[2])
        } else {
            0.0
        };

        d2x + d2y + d2z
    }

    /// Normalize values to [0, 1] range.
    ///
    /// Useful for consistent colormap mapping across different scalar fields.
    pub fn normalize(&self) -> Volume {
        let min = self.values.iter().cloned().fold(f32::INFINITY, f32::min);
        let max = self.values.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
        let range = max - min;

        let values = if range > 0.0 {
            self.values.iter().map(|v| (v - min) / range).collect()
        } else {
            vec![0.5; self.values.len()]
        };

        Volume {
            values,
            dimensions: self.dimensions,
            spacing: self.spacing,
            origin: self.origin,
        }
    }

    /// Get min and max values in the volume.
    pub fn value_range(&self) -> (f32, f32) {
        let min = self.values.iter().cloned().fold(f32::INFINITY, f32::min);
        let max = self.values.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
        (min, max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    #[test]
    fn test_sphere_isosurface() {
        // Create a 3D volume with a sphere SDF
        let size = 20;
        let mut values = Vec::with_capacity(size * size * size);

        for z in 0..size {
            for y in 0..size {
                for x in 0..size {
                    let fx = (x as f32 / (size - 1) as f32) * 2.0 - 1.0;
                    let fy = (y as f32 / (size - 1) as f32) * 2.0 - 1.0;
                    let fz = (z as f32 / (size - 1) as f32) * 2.0 - 1.0;
                    // Signed distance to sphere of radius 0.7
                    let dist = (fx * fx + fy * fy + fz * fz).sqrt() - 0.7;
                    values.push(dist);
                }
            }
        }

        let volume = Volume::new(
            values,
            [size, size, size],
            [2.0 / (size - 1) as f32; 3],
            [-1.0, -1.0, -1.0],
        );

        let mesh = marching_cubes(&volume, 0.0);

        // Should produce a closed mesh with triangles
        assert!(!mesh.positions.is_empty());
        assert!(!mesh.indices.is_empty());
        assert!(mesh.normals.is_some());

        // Triangle count should be reasonable for a sphere
        let tri_count = mesh.indices.len() / 3;
        assert!(tri_count > 100, "Expected more triangles for sphere, got {}", tri_count);
    }

    /// Volume of `f(distance to the origin)` on [-1, 1]^3.
    fn radial_volume(f: impl Fn(f32) -> f32) -> Volume {
        let size = 20;
        let step = 2.0 / (size - 1) as f32;
        let at = |i: usize| i as f32 * step - 1.0;
        let mut values = Vec::with_capacity(size * size * size);
        for z in 0..size {
            for y in 0..size {
                for x in 0..size {
                    values.push(f((at(x).powi(2) + at(y).powi(2) + at(z).powi(2)).sqrt()));
                }
            }
        }
        Volume::new(values, [size; 3], [step; 3], [-1.0; 3])
    }

    /// +1 if all triangles and normals of a surface around the origin face
    /// away from it, -1 if all face towards it; panics when they disagree.
    fn orientation(mesh: &Mesh) -> i32 {
        let vec3 = |values: &[f32], i: usize| Vec3::from_slice(&values[3 * i..]);
        let normals = mesh.normals.as_ref().expect("mesh has normals");
        let mut outward = 0;
        let mut inward = 0;
        let mut count = |d: f32| if d > 0.0 { outward += 1 } else { inward += 1 };

        for triangle in mesh.indices.chunks_exact(3) {
            let [a, b, c] = [0, 1, 2].map(|k| vec3(&mesh.positions, triangle[k] as usize));
            let area = (b - a).cross(c - a);
            if area.length() > 1e-6 {
                count(area.dot(a + b + c));
            }
        }
        for i in 0..mesh.vertex_count() {
            count(vec3(normals, i).dot(vec3(&mesh.positions, i)));
        }

        assert!(outward + inward > 0, "empty surface");
        assert!(outward == 0 || inward == 0, "{} outward, {} inward", outward, inward);
        if outward > 0 { 1 } else { -1 }
    }

    #[test]
    fn test_surface_faces_lower_values() {
        let density = marching_cubes(&radial_volume(|r| 0.7 - r), 0.0);
        assert_eq!(orientation(&density), 1);

        let signed_distance = marching_cubes(&radial_volume(|r| r - 0.7), 0.0);
        assert_eq!(orientation(&signed_distance), -1);
    }

    #[test]
    fn test_flipped_signed_distance_surface_faces_outward() {
        for surface in marching_cubes_multi(&radial_volume(|r| r - 0.7), &[-0.3, 0.0]) {
            assert_eq!(orientation(&surface.mesh.clone().flipped()), 1);
            let twice = surface.mesh.clone().flipped().flipped();
            assert_eq!(twice.indices, surface.mesh.indices);
            assert_eq!(twice.normals, surface.mesh.normals);
        }
    }

    #[test]
    fn test_empty_volume() {
        // Volume entirely above iso-value
        let values = vec![1.0; 8];
        let volume = Volume::new(values, [2, 2, 2], [1.0; 3], [0.0; 3]);
        let mesh = marching_cubes(&volume, 0.0);
        assert!(mesh.positions.is_empty());
    }
}
