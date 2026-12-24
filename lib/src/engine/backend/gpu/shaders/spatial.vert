#version 450
// Vertex shader of the spatial pipelines.
// CPU side uploads a column-major Mat4 (KMF.9 layout:
// cols in order) plus one flat color as push constants.
layout(location = 0) in vec3 position;
layout(push_constant) uniform Push {
    mat4 mvp;
    vec4 color;
} pc;
layout(location = 0) out vec4 out_color;
void main() {
    gl_Position = pc.mvp * vec4(position, 1.0);
    // The camera looks with y up; Vulkan has it down.
    gl_Position.y = -gl_Position.y;
    out_color = pc.color;
}
