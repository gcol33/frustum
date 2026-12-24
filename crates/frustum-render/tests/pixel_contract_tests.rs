//! Pixel-level and audit-level checks of the renderer contract: scene
//! validation, colour space, pixel sizes of points and lines, and the
//! geometry probes of the audit bundle.

use frustum_core::scene::{Bounds, Scene};
use frustum_core::{
    marching_cubes, AxisBounds, AxisBundle, Camera, Light, Material, Mesh, PointCloud, Polyline,
    ScalarMappedMaterial, SolidMaterial, TickSpec, Volume,
};
use frustum_render::{
    compare_for_regression, render_to_png, render_with_audit, RegressionTolerance, RenderConfig,
};
use image::RgbaImage;

const SIZE: u32 = 200;
const BLACK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

fn config(background: [f32; 4]) -> RenderConfig {
    RenderConfig { width: SIZE, height: SIZE, background }
}

fn bounds() -> Bounds {
    Bounds { min: [-10.0; 3], max: [10.0; 3] }
}

/// Orthographic camera on the +z axis looking at the origin. The view is
/// 2 world units high, so with a 200 px image one world unit is 100 px.
fn ortho_camera() -> Camera {
    Camera::orthographic([0.0, 0.0, 5.0], [0.0, 0.0, 0.0], 2.0)
}

fn render(scene: &Scene, background: [f32; 4]) -> RgbaImage {
    let png = render_to_png(scene, &config(background)).expect("render failed");
    image::load_from_memory(&png).expect("decode failed").to_rgba8()
}

fn rgb(img: &RgbaImage, x: u32, y: u32) -> [u8; 3] {
    let p = img.get_pixel(x, y).0;
    [p[0], p[1], p[2]]
}

fn assert_rgb_near(actual: [u8; 3], expected: [u8; 3], tolerance: i32, what: &str) {
    for c in 0..3 {
        assert!(
            (actual[c] as i32 - expected[c] as i32).abs() <= tolerance,
            "{}: got {:?}, expected {:?} (tolerance {})",
            what, actual, expected, tolerance
        );
    }
}

/// Square in the z = `z` plane facing +z, with half side `half`.
fn square(half: f32, z: f32) -> Mesh {
    Mesh::new(
        vec![-half, -half, z, half, -half, z, half, half, z, -half, half, z],
        vec![0, 1, 2, 0, 2, 3],
    )
}

fn is_lit(img: &RgbaImage, x: u32, y: u32) -> bool {
    rgb(img, x, y) != [0, 0, 0]
}

/// Number of non-black pixels in column `x` between rows `y0` and `y1`.
fn column_run(img: &RgbaImage, x: u32, y0: u32, y1: u32) -> u32 {
    (y0..y1).filter(|&y| is_lit(img, x, y)).count() as u32
}

/// Number of non-black pixels in row `y` between columns `x0` and `x1`.
fn row_run(img: &RgbaImage, y: u32, x0: u32, x1: u32) -> u32 {
    (x0..x1).filter(|&x| is_lit(img, x, y)).count() as u32
}

// ============================================================================
// Scene validation
// ============================================================================

fn render_error(mesh: Mesh) -> String {
    let scene = Scene::new(ortho_camera(), bounds()).add_mesh(mesh);
    match render_to_png(&scene, &config(BLACK)) {
        Ok(_) => panic!("an invalid mesh rendered without error"),
        Err(e) => e.to_string(),
    }
}

#[test]
fn test_mesh_index_past_vertex_count_is_an_error() {
    let mesh = Mesh::new(vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0], vec![0, 1, 3]);
    let message = render_error(mesh);
    assert!(message.contains("indices"), "message: {}", message);
}

#[test]
fn test_mesh_index_count_not_multiple_of_three_is_an_error() {
    let mesh = Mesh::new(vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0], vec![0, 1, 2, 0]);
    let message = render_error(mesh);
    assert!(message.contains("indices"), "message: {}", message);
}

#[test]
fn test_mesh_normals_shorter_than_positions_is_an_error() {
    let mesh = Mesh::new(vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0], vec![0, 1, 2])
        .with_normals(vec![0.0, 0.0, 1.0]);
    let message = render_error(mesh);
    assert!(message.contains("normals"), "message: {}", message);
}

#[test]
fn test_audit_of_invalid_mesh_is_an_error() {
    let mesh = Mesh::new(vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0], vec![0, 1, 7]);
    let scene = Scene::new(ortho_camera(), bounds()).add_mesh(mesh);
    assert!(render_with_audit(&scene, &config(BLACK)).is_err());
}

#[test]
fn test_view_along_the_up_vector_is_an_error() {
    let top_down = |up: [f32; 3]| {
        let mut camera = Camera::orthographic([0.0, 5.0, 0.0], [0.0, 0.0, 0.0], 2.0);
        camera.up = up;
        Scene::new(camera, bounds()).add_point_cloud(PointCloud::new(vec![0.0; 3], 20.0))
    };

    let parallel = top_down([0.0, 1.0, 0.0]);
    let message = render_to_png(&parallel, &config(BLACK)).map(|_| ()).unwrap_err().to_string();
    assert!(message.contains("`up`"), "message: {}", message);
    assert!(render_with_audit(&parallel, &config(BLACK)).is_err());

    assert!(is_lit(&render(&top_down([0.0, 0.0, -1.0]), BLACK), 100, 100));
}

// ============================================================================
// Colour space
// ============================================================================

fn viridis_square(scalar: f32) -> Scene {
    let mut mesh = square(0.5, 0.0).with_scalars(vec![scalar; 4]);
    mesh.material_id = Some("v".to_string());
    Scene::new(ortho_camera(), bounds())
        .add_mesh(mesh)
        .add_material(Material::ScalarMapped(ScalarMappedMaterial::new("v", "viridis", [0.0, 1.0])))
}

#[test]
fn test_viridis_endpoints_match_matplotlib() {
    let low = render(&viridis_square(0.0), BLACK);
    assert_rgb_near(rgb(&low, 100, 100), [68, 1, 84], 2, "viridis(0)");

    let high = render(&viridis_square(1.0), BLACK);
    assert_rgb_near(rgb(&high, 100, 100), [253, 231, 37], 2, "viridis(1)");

    let mid = render(&viridis_square(0.5), BLACK);
    assert_rgb_near(rgb(&mid, 100, 100), [33, 145, 140], 2, "viridis(0.5)");
}

#[test]
fn test_solid_material_colour_is_written_as_given() {
    let mut mesh = square(0.5, 0.0);
    mesh.material_id = Some("m".to_string());
    let scene = Scene::new(ortho_camera(), bounds())
        .add_mesh(mesh)
        .add_material(Material::Solid(SolidMaterial::new("m", [0.8, 0.5, 0.2])));

    let img = render(&scene, BLACK);
    assert_rgb_near(rgb(&img, 100, 100), [204, 128, 51], 1, "solid material");
}

#[test]
fn test_background_colour_is_written_as_given() {
    let scene = Scene::new(ortho_camera(), bounds());
    let img = render(&scene, [0.2, 0.4, 0.6, 1.0]);
    assert_rgb_near(rgb(&img, 3, 3), [51, 102, 153], 1, "background");
}

#[test]
fn test_point_and_line_colours_are_written_as_given() {
    let scene = Scene::new(ortho_camera(), bounds())
        .add_material(Material::Solid(SolidMaterial::new("m", [0.8, 0.5, 0.2])))
        .add_point_cloud(PointCloud::new(vec![-0.5, 0.0, 0.0], 20.0).with_material("m"))
        .add_polyline(Polyline::new(vec![0.2, 0.005, 0.0, 0.8, 0.005, 0.0], 9.0).with_material("m"));

    let img = render(&scene, BLACK);
    assert_rgb_near(rgb(&img, 50, 100), [204, 128, 51], 1, "point");
    assert_rgb_near(rgb(&img, 150, 99), [204, 128, 51], 1, "line");
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn linear_to_srgb(c: f32) -> f32 {
    if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

#[test]
fn test_lambert_shading_is_applied_in_linear_light() {
    // Light at 60 degrees from the surface normal: the diffuse term is 0.5
    let color = [0.8, 0.5, 0.2];
    let mut mesh = square(0.5, 0.0).with_normals([0.0, 0.0, 1.0].repeat(4));
    mesh.material_id = Some("m".to_string());
    let scene = Scene::new(ortho_camera(), bounds())
        .add_mesh(mesh)
        .add_material(Material::Solid(SolidMaterial::new("m", color)))
        .with_light(Light::new([3.0f32.sqrt(), 0.0, 1.0], 1.0));

    let expected = color.map(|c| (linear_to_srgb(0.5 * srgb_to_linear(c)) * 255.0).round() as u8);
    let img = render(&scene, BLACK);
    assert_rgb_near(rgb(&img, 100, 100), expected, 2, "half-lit colour");
}

// ============================================================================
// Pixel sizes of points and lines
// ============================================================================

#[test]
fn test_each_point_cloud_uses_its_own_point_size() {
    let scene = Scene::new(ortho_camera(), bounds())
        .add_point_cloud(PointCloud::new(vec![-0.5, 0.005, 0.0], 6.0))
        .add_point_cloud(PointCloud::new(vec![0.5, 0.005, 0.0], 20.0));

    let img = render(&scene, BLACK);
    let small = row_run(&img, 99, 0, 100);
    let large = row_run(&img, 99, 100, 200);
    assert!((5..=7).contains(&small), "6 px point is {} px wide", small);
    assert!((19..=21).contains(&large), "20 px point is {} px wide", large);
}

#[test]
fn test_point_size_does_not_depend_on_distance() {
    let camera = Camera::perspective([0.0, 0.0, 5.0], [0.0, 0.0, 0.0], 45.0);
    let scene = Scene::new(camera, bounds())
        .add_point_cloud(PointCloud::new(vec![-0.5, 0.0, 2.0, 0.5, 0.0, -4.0], 12.0));

    let img = render(&scene, BLACK);
    let near = (0..SIZE).map(|y| row_run(&img, y, 0, 100)).max().unwrap();
    let far = (0..SIZE).map(|y| row_run(&img, y, 100, 200)).max().unwrap();
    assert!((11..=13).contains(&near), "near point is {} px wide", near);
    assert!((11..=13).contains(&far), "far point is {} px wide", far);
}

#[test]
fn test_polyline_width_is_in_pixels() {
    let scene = Scene::new(ortho_camera(), bounds())
        .add_polyline(Polyline::new(vec![-0.8, 0.505, 0.0, 0.8, 0.505, 0.0], 1.0))
        .add_polyline(Polyline::new(vec![-0.8, -0.495, 0.0, 0.8, -0.495, 0.0], 7.0));

    let img = render(&scene, BLACK);
    let thin = column_run(&img, 100, 0, 100);
    let thick = column_run(&img, 100, 100, 200);
    assert_eq!(thin, 1, "1 px line is {} px thick", thin);
    assert_eq!(thick, 7, "7 px line is {} px thick", thick);
}

#[test]
fn test_diagonal_and_vertical_lines_keep_their_width() {
    let scene = Scene::new(ortho_camera(), bounds())
        .add_polyline(Polyline::new(vec![-0.495, -0.8, 0.0, -0.495, 0.8, 0.0], 5.0));

    let img = render(&scene, BLACK);
    let width = row_run(&img, 100, 0, 200);
    assert_eq!(width, 5, "5 px vertical line is {} px wide", width);
}

#[test]
fn test_axes_line_width_is_in_pixels() {
    let axes = AxisBundle::new(
        "axes",
        AxisBounds { min: [-0.8, -0.495, 0.0], max: [0.8, 0.8, 0.0] },
    )
    .with_axes(vec![frustum_core::Axis::X])
    .with_ticks(TickSpec::None)
    .with_line_width(5.0);
    let scene = Scene::new(ortho_camera(), bounds()).add_axes(axes);

    let img = render(&scene, BLACK);
    let thickness = column_run(&img, 100, 0, 200);
    assert_eq!(thickness, 5, "5 px axis line is {} px thick", thickness);
}

#[test]
fn test_line_crossing_the_near_plane_is_drawn_up_to_it() {
    // The segment starts behind the camera and ends in front of it, at
    // x = 0.5 in a view that is about 4.14 world units wide at the origin
    let camera = Camera::perspective([0.0, 0.0, 5.0], [0.0, 0.0, 0.0], 45.0);
    let scene = Scene::new(camera, bounds())
        .add_polyline(Polyline::new(vec![-2.0, 0.0, 8.0, 0.5, 0.0, 0.0], 3.0));

    let img = render(&scene, BLACK);
    assert!(is_lit(&img, 120, 100), "the part of the line in front of the camera is missing");
    assert!(!is_lit(&img, 130, 100), "the line extends past its end point");
    assert_eq!(column_run(&img, 110, 0, 200), 3, "line thickness");
}

// ============================================================================
// Geometry probes of the audit bundle
// ============================================================================

fn audit(scene: &Scene) -> frustum_render::AuditBundle {
    render_with_audit(scene, &config(BLACK)).expect("render failed").1
}

fn square_scene(z: f32) -> Scene {
    Scene::new(ortho_camera(), bounds()).add_mesh(square(0.5, z))
}

#[test]
fn test_depth_stats_are_read_from_the_depth_buffer() {
    let camera = ortho_camera();
    let depth_of = |z: f32| (5.0 - z - camera.near) / (camera.far - camera.near);

    let a = audit(&square_scene(0.0));
    let depth = &a.geometry.depth_stats;
    let expected = depth_of(0.0);
    assert!((depth.min - expected).abs() < 1e-4, "min {} vs {}", depth.min, expected);
    assert!((depth.max - expected).abs() < 1e-4, "max {} vs {}", depth.max, expected);
    assert!((depth.mean - expected).abs() < 1e-4, "mean {} vs {}", depth.mean, expected);
    // The square covers 100 x 100 of the 200 x 200 pixels
    assert!((depth.far_plane_percentage - 75.0).abs() < 1.0, "far plane {}%", depth.far_plane_percentage);
}

#[test]
fn test_regression_comparison_detects_a_depth_change() {
    let near = audit(&square_scene(0.0));
    let far = audit(&square_scene(-200.0));

    let result = compare_for_regression(&near, &far, RegressionTolerance::default());
    assert!(!result.matches, "a square moved 200 units back compares as unchanged");
    assert!(
        result.differences.iter().any(|d| d.contains("depth")),
        "differences: {:?}",
        result.differences
    );
}

#[test]
fn test_geometry_behind_the_camera_is_not_visible() {
    let a = audit(&square_scene(20.0));
    assert!(!a.geometry.geometry_visible);
    assert_eq!(a.geometry.clipped_count, 2);
    assert_eq!(a.geometry.depth_stats.far_plane_percentage, 100.0);
    assert!(
        a.invariants.warnings.iter().any(|w| w.message.contains("No geometry visible")),
        "warnings: {:?}",
        a.invariants.warnings
    );
}

#[test]
fn test_visible_geometry_reports_ndc_bounds() {
    let a = audit(&square_scene(0.0));
    assert!(a.geometry.geometry_visible);
    assert_eq!(a.geometry.clipped_count, 0);
    assert_eq!(a.geometry.degenerate_count, 0);
    assert_eq!(a.geometry.backface_count, 0);
    assert!(!a.geometry.has_invalid_values);

    let ndc = a.geometry.ndc_bounds.expect("visible geometry has NDC bounds");
    for axis in 0..2 {
        assert!((ndc.min[axis] + 0.5).abs() < 1e-4, "ndc min {:?}", ndc.min);
        assert!((ndc.max[axis] - 0.5).abs() < 1e-4, "ndc max {:?}", ndc.max);
    }
}

#[test]
fn test_degenerate_and_back_facing_triangles_are_counted() {
    // One zero-area triangle, one triangle wound clockwise as seen from +z
    let mesh = Mesh::new(
        vec![
            0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 0.25, 0.0, 0.0,
            -0.5, -0.5, 0.0, -0.5, 0.5, 0.0, 0.0, -0.5, 0.0,
        ],
        vec![0, 1, 2, 3, 4, 5],
    );
    let scene = Scene::new(ortho_camera(), bounds())
        .add_mesh(mesh)
        .add_polyline(Polyline::new(vec![0.1, 0.1, 0.0, 0.1, 0.1, 0.0], 1.0));

    let a = audit(&scene);
    assert_eq!(a.geometry.degenerate_count, 2, "zero-area triangle and zero-length segment");
    assert_eq!(a.geometry.backface_count, 1);
}

#[test]
fn test_non_finite_projection_is_reported() {
    let mesh = Mesh::new(
        vec![0.0, 0.0, 0.0, 0.5, 0.0, 0.0, f32::NAN, 0.5, 0.0],
        vec![0, 1, 2],
    );
    let a = audit(&Scene::new(ortho_camera(), bounds()).add_mesh(mesh));
    assert!(a.geometry.has_invalid_values);
}

#[test]
fn test_flipped_signed_distance_sphere_shows_its_near_side() {
    let n = 32;
    let step = 2.0 / (n - 1) as f32;
    let at = |i: usize| i as f32 * step - 1.0;
    let mut values = Vec::with_capacity(n * n * n);
    for z in 0..n {
        for y in 0..n {
            for x in 0..n {
                values.push((at(x).powi(2) + at(y).powi(2) + at(z).powi(2)).sqrt() - 0.7);
            }
        }
    }
    let sdf = Volume::new(values, [n; 3], [step; 3], [-1.0; 3]);
    let sphere = marching_cubes(&sdf, 0.0);

    // World z of the drawn surface point nearest to the camera
    let camera = ortho_camera();
    let nearest_z = |mesh: Mesh| {
        let bundle = audit(&Scene::new(ortho_camera(), bounds()).add_mesh(mesh));
        camera.position[2] - camera.near - bundle.geometry.depth_stats.min * (camera.far - camera.near)
    };

    let front = nearest_z(sphere.clone().flipped());
    assert!((front - 0.7).abs() < 0.02, "flipped sphere starts at z = {}", front);
    let back = nearest_z(sphere);
    assert!(back < 0.05, "unflipped sphere starts at z = {}", back);
}
