pub(super) type Mat4Cols = [[f32; 4]; 4];

pub(super) const MAT4_IDENTITY: Mat4Cols = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

pub(super) fn vec3_normalize(v: [f32; 3]) -> [f32; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len > 1e-6 {
        [v[0] / len, v[1] / len, v[2] / len]
    } else {
        [0.0, 0.0, 0.0]
    }
}

pub(super) fn vec3_dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub(super) fn quat_normalize(q: [f32; 4]) -> [f32; 4] {
    let len = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if len > 1e-6 {
        [q[0] / len, q[1] / len, q[2] / len, q[3] / len]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

pub(super) fn vec3_lerp(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

pub(super) fn quat_slerp(a: [f32; 4], mut b: [f32; 4], t: f32) -> [f32; 4] {
    let mut dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    if dot < 0.0 {
        dot = -dot;
        b = [-b[0], -b[1], -b[2], -b[3]];
    }
    if dot > 0.9995 {
        return quat_normalize([
            a[0] + (b[0] - a[0]) * t,
            a[1] + (b[1] - a[1]) * t,
            a[2] + (b[2] - a[2]) * t,
            a[3] + (b[3] - a[3]) * t,
        ]);
    }
    let theta_0 = dot.clamp(-1.0, 1.0).acos();
    let sin_theta_0 = theta_0.sin();
    if sin_theta_0.abs() < 1e-6 {
        return a;
    }
    let theta = theta_0 * t;
    let s1 = theta.sin() / sin_theta_0;
    let s0 = theta.cos() - dot * s1;
    quat_normalize([
        s0 * a[0] + s1 * b[0],
        s0 * a[1] + s1 * b[1],
        s0 * a[2] + s1 * b[2],
        s0 * a[3] + s1 * b[3],
    ])
}

pub(super) fn mat4_from_unit_quat_translation(q: [f32; 4], t: [f32; 3]) -> Mat4Cols {
    let [x, y, z, w] = q;
    let xx = x * x;
    let yy = y * y;
    let zz = z * z;
    let xy = x * y;
    let xz = x * z;
    let yz = y * z;
    let wx = w * x;
    let wy = w * y;
    let wz = w * z;
    [
        [1.0 - 2.0 * (yy + zz), 2.0 * (xy + wz), 2.0 * (xz - wy), 0.0],
        [2.0 * (xy - wz), 1.0 - 2.0 * (xx + zz), 2.0 * (yz + wx), 0.0],
        [2.0 * (xz + wy), 2.0 * (yz - wx), 1.0 - 2.0 * (xx + yy), 0.0],
        [t[0], t[1], t[2], 1.0],
    ]
}

pub fn m3_mat4_mul(a: Mat4Cols, b: Mat4Cols) -> Mat4Cols {
    mat4_mul(a, b)
}

pub fn m3_bone_matrix_yup(bone_zup: Mat4Cols, parent_scale: f32, child_scale: f32) -> Mat4Cols {
    let s = child_scale;
    [
        [
            bone_zup[0][0] * s,
            bone_zup[0][2] * s,
            -bone_zup[0][1] * s,
            0.0,
        ],
        [
            bone_zup[2][0] * s,
            bone_zup[2][2] * s,
            -bone_zup[2][1] * s,
            0.0,
        ],
        [
            -bone_zup[1][0] * s,
            -bone_zup[1][2] * s,
            bone_zup[1][1] * s,
            0.0,
        ],
        [
            bone_zup[3][0] * parent_scale,
            bone_zup[3][2] * parent_scale,
            -bone_zup[3][1] * parent_scale,
            1.0,
        ],
    ]
}

pub(super) fn mat4_mul(a: Mat4Cols, b: Mat4Cols) -> Mat4Cols {
    let mut out = [[0.0f32; 4]; 4];
    for c in 0..4 {
        for r in 0..4 {
            out[c][r] =
                a[0][r] * b[c][0] + a[1][r] * b[c][1] + a[2][r] * b[c][2] + a[3][r] * b[c][3];
        }
    }
    out
}

pub(super) fn mat4_mul_vec4(m: Mat4Cols, v: [f32; 4]) -> [f32; 4] {
    [
        m[0][0] * v[0] + m[1][0] * v[1] + m[2][0] * v[2] + m[3][0] * v[3],
        m[0][1] * v[0] + m[1][1] * v[1] + m[2][1] * v[2] + m[3][1] * v[3],
        m[0][2] * v[0] + m[1][2] * v[1] + m[2][2] * v[2] + m[3][2] * v[3],
        m[0][3] * v[0] + m[1][3] * v[1] + m[2][3] * v[2] + m[3][3] * v[3],
    ]
}

pub fn m3_model_matrix_ypr(
    world_pos: [f32; 3],
    yaw: f32,
    pitch: f32,
    roll: f32,
    scale: f32,
) -> [[f32; 4]; 4] {
    let (sy, cy) = yaw.sin_cos();
    let (sp, cp) = pitch.sin_cos();
    let (sr, cr) = roll.sin_cos();

    // Myth III builds Rz(yaw + pi/2) * Rx(pitch) * Ry(roll) in Z-up world space, then
    // we conjugate by the Mandrake local/world axis maps (dX = -wx, dY = wz, dZ = wy;
    // lx = px, ly = -pz, lz = py).
    let my = [[-sy, -cy, 0.0], [cy, -sy, 0.0], [0.0, 0.0, 1.0]];
    let mp = [[1.0, 0.0, 0.0], [0.0, cp, sp], [0.0, -sp, cp]];
    let mr = [[cr, 0.0, -sr], [0.0, 1.0, 0.0], [sr, 0.0, cr]];

    let mul3 = |a: [[f32; 3]; 3], b: [[f32; 3]; 3]| -> [[f32; 3]; 3] {
        let mut out = [[0.0f32; 3]; 3];
        for r in 0..3 {
            for c in 0..3 {
                out[r][c] = a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c];
            }
        }
        out
    };
    let m = mul3(mul3(my, mp), mr);

    [
        [-m[0][0] * scale, m[2][0] * scale, m[1][0] * scale, 0.0],
        [-m[0][2] * scale, m[2][2] * scale, m[1][2] * scale, 0.0],
        [m[0][1] * scale, -m[2][1] * scale, -m[1][1] * scale, 0.0],
        [world_pos[0], world_pos[1], world_pos[2], 1.0],
    ]
}

pub fn m3_model_matrix_angles(
    world_pos: [f32; 3],
    facing: u16,
    pitch: i16,
    roll: i16,
    scale: f32,
) -> [[f32; 4]; 4] {
    let to_rad = std::f32::consts::TAU / 65536.0;
    m3_model_matrix_ypr(
        world_pos,
        f32::from(facing) * to_rad,
        f32::from(pitch) * to_rad,
        f32::from(roll) * to_rad,
        scale,
    )
}

pub fn m3_model_matrix(world_pos: [f32; 3], facing: u16, scale: f32) -> [[f32; 4]; 4] {
    m3_model_matrix_angles(world_pos, facing, 0, 0, scale)
}
