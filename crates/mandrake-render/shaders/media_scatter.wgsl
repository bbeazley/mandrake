struct ScatterEntry {
    dst: u32,
    src: u32,
};

@group(0) @binding(0)
var<storage, read> positions: array<f32>;

@group(0) @binding(1)
var<storage, read> scatters: array<ScatterEntry>;

@group(0) @binding(2)
var<storage, read_write> vertices: array<f32>;

@compute @workgroup_size(64)
fn cs_main(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if (i >= arrayLength(&scatters)) {
        return;
    }
    let entry = scatters[i];
    let src = entry.src * 3u;
    let dst = entry.dst * 6u;
    vertices[dst + 0u] = positions[src + 0u];
    vertices[dst + 1u] = positions[src + 1u];
    vertices[dst + 2u] = positions[src + 2u];
}
