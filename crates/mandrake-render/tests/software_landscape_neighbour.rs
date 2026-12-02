const TERRAIN_WGSL: &str = include_str!("../shaders/terrain.wgsl");

fn parse_wgsl_u32_const(source: &str, name: &str) -> u32 {
    let prefix = format!("const {name}: u32 = ");
    let line = source
        .lines()
        .find(|line| line.trim_start().starts_with(&prefix))
        .unwrap_or_else(|| panic!("missing `{prefix}` in terrain.wgsl"));
    let rhs = line
        .trim_start()
        .strip_prefix(&prefix)
        .unwrap()
        .trim_end()
        .strip_suffix(';')
        .expect("missing trailing `;`")
        .strip_suffix('u')
        .expect("missing trailing `u`");
    if let Some(hex) = rhs.strip_prefix("0x").or_else(|| rhs.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16).expect("invalid hex u32 literal")
    } else {
        rhs.parse::<u32>().expect("invalid decimal u32 literal")
    }
}

#[test]
fn packed_software_neighbour_constants_match_all_16_offsets() {
    let expected: [(i32, i32); 16] = [
        (-1, 0),
        (0, -1),
        (1, -1),
        (0, -1),
        (-1, -1),
        (0, 0),
        (0, 0),
        (1, 0),
        (-1, 0),
        (0, 0),
        (0, 0),
        (1, 1),
        (0, 1),
        (-1, 1),
        (0, 1),
        (1, 0),
    ];

    assert!(
        !TERRAIN_WGSL.contains("var neighbour"),
        "software_landscape_grad must not declare a thread-local `var neighbour` array"
    );

    let packed_dx = parse_wgsl_u32_const(TERRAIN_WGSL, "SOFTWARE_NEIGHBOUR_DX");
    let packed_dy = parse_wgsl_u32_const(TERRAIN_WGSL, "SOFTWARE_NEIGHBOUR_DY");

    for fy in 0..4i32 {
        for fx in 0..4i32 {
            let idx = (fy * 4 + fx) as usize;
            let shift = (idx as u32) * 2;
            let dx = ((packed_dx >> shift) & 3) as i32 - 1;
            let dy = ((packed_dy >> shift) & 3) as i32 - 1;
            assert_eq!(
                (dx, dy),
                expected[idx],
                "mismatch at frac=({fx}, {fy}) (index {idx})"
            );
        }
    }
}
