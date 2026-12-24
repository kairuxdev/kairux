// Kairux GPU image fragment shader (Phase 05B).
// Regenerate SPIR-V (committed next to this source):
//   glslc -fshader-stage=frag image.frag -o image.frag.spv
#version 450
layout(set = 0, binding = 0) uniform sampler2D tex;
layout(location = 0) in vec2 v_logical;
layout(location = 1) in vec2 v_rect_min;
layout(location = 2) in vec2 v_rect_size;
layout(location = 3) in float v_radius;
layout(location = 4) in vec2 v_uv;
layout(location = 5) in float v_opacity;
layout(location = 0) out vec4 out_color;
float rounded_box_sdf(vec2 p, vec2 b, float r) {
    vec2 q = abs(p) - b + r;
    return length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0) - r;
}
void main() {
    vec4 texel = texture(tex, v_uv);
    vec2 local = v_logical - v_rect_min;
    vec2 p = local - v_rect_size * 0.5;
    float sd = rounded_box_sdf(p, v_rect_size * 0.5, v_radius);
    float aa = max(fwidth(sd), 1e-4);
    float cov = clamp(0.5 - sd / aa, 0.0, 1.0);
    // A negative opacity marks a premultiplied texture (3D views:
    // their resolved edges mix color with transparent pixels).
    if (v_opacity < 0.0 && texel.a > 0.0) {
        texel.rgb /= texel.a;
    }
    out_color = vec4(texel.rgb, texel.a * abs(v_opacity) * cov);
}
