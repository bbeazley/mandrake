use super::*;

pub(super) fn apply_world_inv_inertia(
    q: [f32; 4],
    inv_i_local: [f32; 3],
    v_world: [f32; 3],
) -> [f32; 3] {
    let v_local = quat_rotate_vec3(quat_conj(q), v_world);
    let scaled = [
        v_local[0] * inv_i_local[0],
        v_local[1] * inv_i_local[1],
        v_local[2] * inv_i_local[2],
    ];
    quat_rotate_vec3(q, scaled)
}

pub(super) fn world_inv_inertia_quad(q: [f32; 4], inv_i_local: [f32; 3], u_world: [f32; 3]) -> f32 {
    let u_local = quat_rotate_vec3(quat_conj(q), u_world);
    u_local[0] * u_local[0] * inv_i_local[0]
        + u_local[1] * u_local[1] * inv_i_local[1]
        + u_local[2] * u_local[2] * inv_i_local[2]
}

pub(super) fn apply_angular_delta(q: [f32; 4], dtheta: [f32; 3]) -> [f32; 4] {
    let len_sq = vec3_len_sq(dtheta);
    if len_sq < 1e-12 {
        return q;
    }
    if len_sq < 2.5e-3 {
        let dq = quat_mul([dtheta[0], dtheta[1], dtheta[2], 0.0], q);
        quat_normalize([
            q[0] + 0.5 * dq[0],
            q[1] + 0.5 * dq[1],
            q[2] + 0.5 * dq[2],
            q[3] + 0.5 * dq[3],
        ])
    } else {
        let angle = len_sq.sqrt();
        let (s, c) = (0.5 * angle).sin_cos();
        let k = s / angle;
        let q_step = [dtheta[0] * k, dtheta[1] * k, dtheta[2] * k, c];
        quat_normalize(quat_mul(q_step, q))
    }
}

pub(super) fn quat_to_axis_angle(mut q: [f32; 4]) -> ([f32; 3], f32) {
    if q[3] < 0.0 {
        q = [-q[0], -q[1], -q[2], -q[3]];
    }
    let v_len = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2]).sqrt();
    if v_len < 1e-6 {
        return ([0.0, 1.0, 0.0], 0.0);
    }
    let angle = 2.0 * v_len.atan2(q[3]);
    ([q[0] / v_len, q[1] / v_len, q[2] / v_len], angle)
}

pub(super) fn project_perp_unit(v: [f32; 3], axis: [f32; 3]) -> [f32; 3] {
    let p = vec3_sub(v, vec3_scale(axis, vec3_dot(v, axis)));
    if vec3_len_sq(p) > 1e-8 {
        vec3_normalize(p)
    } else {
        any_orthogonal_unit(axis)
    }
}

pub(super) fn clamp_ang_velocity(w: [f32; 3]) -> [f32; 3] {
    if !w[0].is_finite() || !w[1].is_finite() || !w[2].is_finite() {
        return [0.0; 3];
    }
    let speed_sq = vec3_len_sq(w);
    if speed_sq > MAX_PROP_ANG_SPEED * MAX_PROP_ANG_SPEED {
        vec3_scale(w, MAX_PROP_ANG_SPEED / speed_sq.sqrt())
    } else {
        w
    }
}

pub(super) fn clamp_body_omega(w: [f32; 3]) -> [f32; 3] {
    if !w[0].is_finite() || !w[1].is_finite() || !w[2].is_finite() {
        return [0.0; 3];
    }
    let speed_sq = vec3_len_sq(w);
    if speed_sq > MAX_BODY_OMEGA * MAX_BODY_OMEGA {
        vec3_scale(w, MAX_BODY_OMEGA / speed_sq.sqrt())
    } else {
        w
    }
}

pub(super) fn integrate_quat(q: [f32; 4], omega: [f32; 3], dt: f32) -> [f32; 4] {
    let half = 0.5 * dt;
    let dq = quat_mul([omega[0], omega[1], omega[2], 0.0], q);
    quat_normalize([
        q[0] + dq[0] * half,
        q[1] + dq[1] * half,
        q[2] + dq[2] * half,
        q[3] + dq[3] * half,
    ])
}

pub(super) fn clamp_velocity(v: [f32; 3]) -> [f32; 3] {
    if !v[0].is_finite() || !v[1].is_finite() || !v[2].is_finite() {
        return [0.0; 3];
    }
    let speed_sq = vec3_len_sq(v);
    if speed_sq > MAX_BODY_SPEED * MAX_BODY_SPEED {
        vec3_scale(v, MAX_BODY_SPEED / speed_sq.sqrt())
    } else {
        v
    }
}

pub(super) fn sanitize_up_normal(n: [f32; 3]) -> [f32; 3] {
    if !n[0].is_finite() || !n[1].is_finite() || !n[2].is_finite() {
        return [0.0, 1.0, 0.0];
    }
    let u = vec3_normalize(n);
    if vec3_len_sq(u) < 1e-6 || u[1] <= 0.0 {
        [0.0, 1.0, 0.0]
    } else {
        u
    }
}

pub(super) fn vec3_add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub(super) fn vec3_sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub(super) fn vec3_scale(v: [f32; 3], s: f32) -> [f32; 3] {
    [v[0] * s, v[1] * s, v[2] * s]
}

pub(super) fn vec3_len_sq(v: [f32; 3]) -> f32 {
    v[0] * v[0] + v[1] * v[1] + v[2] * v[2]
}

pub(super) fn vec3_len(v: [f32; 3]) -> f32 {
    vec3_len_sq(v).sqrt()
}

pub(super) fn vec3_cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub(super) fn any_orthogonal_unit(v: [f32; 3]) -> [f32; 3] {
    let ref_axis = if v[0].abs() < 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    vec3_normalize(vec3_cross(v, ref_axis))
}

pub(super) fn orthonormalize_basis(
    c0: [f32; 3],
    c1: [f32; 3],
    c2: [f32; 3],
) -> ([f32; 3], [f32; 3], [f32; 3]) {
    let u0 = {
        let n = vec3_normalize(c0);
        if vec3_len_sq(n) < 1e-6 {
            [1.0, 0.0, 0.0]
        } else {
            n
        }
    };
    let c1_orth = vec3_sub(c1, vec3_scale(u0, vec3_dot(c1, u0)));
    let u1 = {
        let n = vec3_normalize(c1_orth);
        if vec3_len_sq(n) < 1e-6 {
            any_orthogonal_unit(u0)
        } else {
            n
        }
    };
    let u2 = vec3_normalize(vec3_cross(u0, u1));
    let _ = c2;
    (u0, u1, u2)
}

pub(super) fn quat_conj(q: [f32; 4]) -> [f32; 4] {
    [-q[0], -q[1], -q[2], q[3]]
}

pub(super) fn quat_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

pub(super) fn quat_rotate_vec3(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let qv = [q[0], q[1], q[2]];
    let t = vec3_scale(vec3_cross(qv, v), 2.0);
    vec3_add(vec3_add(v, vec3_scale(t, q[3])), vec3_cross(qv, t))
}

pub(super) fn quat_from_mat3(c0: [f32; 3], c1: [f32; 3], c2: [f32; 3]) -> [f32; 4] {
    let m00 = c0[0];
    let m10 = c0[1];
    let m20 = c0[2];
    let m01 = c1[0];
    let m11 = c1[1];
    let m21 = c1[2];
    let m02 = c2[0];
    let m12 = c2[1];
    let m22 = c2[2];

    let trace = m00 + m11 + m22;
    let q = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        [(m21 - m12) / s, (m02 - m20) / s, (m10 - m01) / s, 0.25 * s]
    } else if m00 > m11 && m00 > m22 {
        let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
        [0.25 * s, (m01 + m10) / s, (m02 + m20) / s, (m21 - m12) / s]
    } else if m11 > m22 {
        let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
        [(m01 + m10) / s, 0.25 * s, (m12 + m21) / s, (m02 - m20) / s]
    } else {
        let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
        [(m02 + m20) / s, (m12 + m21) / s, 0.25 * s, (m10 - m01) / s]
    };
    quat_normalize(q)
}
