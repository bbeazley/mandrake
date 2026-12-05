use super::*;

#[test]
fn sleeping_corpse_grid_rejects_non_finite_and_bounds_cell_span() {
    let mut grid = SleepingCorpseGrid::new(2.0);
    let sphere = CorpseSphere {
        center: [0.0, 0.0, 0.0],
        radius: 0.5,
    };
    grid.insert(
        1,
        Aabb2d {
            min_x: f32::NAN,
            max_x: 1.0,
            min_z: 0.0,
            max_z: 1.0,
        },
        vec![sphere],
    );
    grid.insert(
        2,
        Aabb2d {
            min_x: f32::NEG_INFINITY,
            max_x: f32::INFINITY,
            min_z: 0.0,
            max_z: 1.0,
        },
        vec![sphere],
    );
    grid.insert(
        3,
        Aabb2d {
            min_x: 2.0,
            max_x: 1.0,
            min_z: 0.0,
            max_z: 1.0,
        },
        vec![sphere],
    );
    assert!(grid.is_empty());

    grid.insert(
        4,
        Aabb2d {
            min_x: -1.0e6,
            max_x: 1.0e6,
            min_z: -1.0e6,
            max_z: 1.0e6,
        },
        vec![sphere],
    );
    assert_eq!(grid.len(), 1);
    let max_cells =
        (SleepingCorpseGrid::MAX_CELL_SPAN as usize) * (SleepingCorpseGrid::MAX_CELL_SPAN as usize);
    assert!(grid.cells.len() <= max_cells);
    assert_eq!(grid.query_in_radius([0.0, 0.0, 0.0], 1.0e6), vec![4]);

    assert!(grid.query_in_radius([f32::NAN, 0.0, 0.0], 2.0).is_empty());
    assert!(
        grid.query_in_radius([0.0, 0.0, 0.0], f32::INFINITY)
            .is_empty()
    );
    let mut count = 0usize;
    grid.query_spheres(f32::NAN, 0.0, 1.0, None, |_| count += 1);
    grid.query_spheres(0.0, f32::INFINITY, 1.0, None, |_| count += 1);
    grid.query_spheres(0.0, 0.0, f32::NAN, None, |_| count += 1);
    assert_eq!(count, 0);
    grid.query_spheres(0.0, 0.0, 1.0e6, None, |_| count += 1);
    assert_eq!(count, 1);
}
