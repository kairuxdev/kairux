#version 450
// Vertex shader of the spatial pipelines. Positions are
// relative to the camera: the CPU takes its place away from
// the instances, so scenes far from the origin stay exact.
layout(location = 0) in vec3 position;
// Zero when the mesh has no normals.
layout(location = 1) in vec3 normal;
// Rows of the instance transform.
layout(location = 2) in vec4 row_x;
layout(location = 3) in vec4 row_y;
layout(location = 4) in vec4 row_z;
// Color and metallic; emissive and roughness.
layout(location = 5) in vec4 surface;
layout(location = 6) in vec4 glow;
layout(push_constant) uniform Push {
    // Column-major, without the place of the camera.
    mat4 view_proj;
} pc;
layout(location = 0) flat out vec4 out_surface;
layout(location = 1) out vec3 out_position;
layout(location = 2) out vec3 out_normal;
layout(location = 3) flat out vec4 out_glow;

void main() {
    vec4 local = vec4(position, 1.0);
    vec3 place = vec3(dot(row_x, local), dot(row_y, local), dot(row_z, local));
    gl_Position = pc.view_proj * vec4(place, 1.0);
    // The camera looks with y up; Vulkan has it down.
    gl_Position.y = -gl_Position.y;
    out_surface = surface;
    out_glow = glow;
    out_position = place;
    // Normals follow the cofactors of the transform, which also
    // holds for uneven scales. Mirrored instances flip them.
    vec3 x = cross(row_y.xyz, row_z.xyz);
    vec3 y = cross(row_z.xyz, row_x.xyz);
    vec3 z = cross(row_x.xyz, row_y.xyz);
    float side = sign(dot(row_x.xyz, x));
    out_normal = side * vec3(dot(x, normal), dot(y, normal), dot(z, normal));
}
