// Kairux GPU glyph vertex shader (Phase 05C).
// Regenerate SPIR-V (committed next to this source):
//   glslc -fshader-stage=vert text.vert -o text.vert.spv
// Vertex layout (8 floats, stride 32): ndc, uv, rgb, gamma
// (0 encoded, 1 linear, 2 color glyph).
#version 450
layout(location = 0) in vec2 in_ndc;
layout(location = 1) in vec2 in_uv;
layout(location = 2) in vec3 in_color;
layout(location = 3) in float in_gamma_linear;
layout(location = 0) out vec2 v_uv;
layout(location = 1) out vec3 v_color;
layout(location = 2) out float v_gamma;
void main() {
    gl_Position = vec4(in_ndc, 0.0, 1.0);
    v_uv = in_uv;
    v_color = in_color;
    v_gamma = in_gamma_linear;
}
