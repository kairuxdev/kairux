#version 450
// Vertex shader of the spatial pipelines: spatial.vert.spv for
// rigid objects and, with -DSKINNED, spatial_skinned.vert.spv for
// those with joints. Positions are
// relative to the camera: the CPU takes its place away from
// the instances, so scenes far from the origin stay exact.
layout(location = 0) in vec3 position;
// Zero when the mesh has no normals.
layout(location = 1) in vec3 normal;
// Zero when the mesh has no texture coordinates.
layout(location = 2) in vec2 tex_coord;
// Rows of the instance transform.
layout(location = 3) in vec4 row_x;
layout(location = 4) in vec4 row_y;
layout(location = 5) in vec4 row_z;
// Color and metallic; emissive and roughness.
layout(location = 6) in vec4 surface;
layout(location = 7) in vec4 glow;
#ifdef SKINNED
layout(location = 8) in uvec4 joints;
layout(location = 9) in vec4 weights;
// Rows of the place where each joint takes the mesh.
layout(set = 0, binding = 1, std430) readonly buffer Joints {
    vec4 rows[];
} pose;
#endif
layout(push_constant) uniform Push {
    // Column-major, without the place of the camera.
    mat4 view_proj;
    // The joints of an instance start at x + y * its index.
    uvec2 joints;
} pc;
layout(location = 0) flat out vec4 out_surface;
layout(location = 1) out vec3 out_position;
layout(location = 2) out vec3 out_normal;
layout(location = 3) flat out vec4 out_glow;
layout(location = 4) out vec2 out_tex_coord;

// Normals follow the cofactors of a transform, which also holds
// for uneven scales. Mirrored ones flip them.
vec3 turned(vec3 a, vec3 b, vec3 c, vec3 v) {
    vec3 x = cross(b, c);
    vec3 y = cross(c, a);
    vec3 z = cross(a, b);
    return sign(dot(a, x)) * vec3(dot(x, v), dot(y, v), dot(z, v));
}

void main() {
    vec4 local = vec4(position, 1.0);
    vec3 facing = normal;
#ifdef SKINNED
    uint first = pc.joints.x + pc.joints.y * uint(gl_InstanceIndex);
    // The weights may add up to a bit more or less than one.
    vec4 part = weights / dot(weights, vec4(1.0));
    vec4 rows[3] = vec4[3](vec4(0.0), vec4(0.0), vec4(0.0));
    for (int i = 0; i < 4; i++) {
        uint joint = 3u * (first + joints[i]);
        rows[0] += part[i] * pose.rows[joint];
        rows[1] += part[i] * pose.rows[joint + 1u];
        rows[2] += part[i] * pose.rows[joint + 2u];
    }
    local.xyz = vec3(dot(rows[0], local), dot(rows[1], local), dot(rows[2], local));
    facing = turned(rows[0].xyz, rows[1].xyz, rows[2].xyz, normal);
#endif
    vec3 place = vec3(dot(row_x, local), dot(row_y, local), dot(row_z, local));
    gl_Position = pc.view_proj * vec4(place, 1.0);
    // The camera looks with y up; Vulkan has it down.
    gl_Position.y = -gl_Position.y;
    out_surface = surface;
    out_glow = glow;
    out_tex_coord = tex_coord;
    out_position = place;
    out_normal = turned(row_x.xyz, row_y.xyz, row_z.xyz, facing);
}
