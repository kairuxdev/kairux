// Kairux GPU glyph fragment shader (Phase 05C).
// Regenerate SPIR-V (committed next to this source):
//   glslc -fshader-stage=frag text.frag -o text.frag.spv
// Binding 0 reads the destination written by subpass 0 of
// this render pass (input attachment), so gamma-correct
// blending (GammaMode::Linear, the CPU painter's default)
// is reproduced in-shader instead of relying on fixed
//-function blending in encoded space.
#version 450
layout(input_attachment_index = 0, binding = 0) uniform subpassInput dst_color;
layout(set = 0, binding = 1) uniform sampler2D atlas;
layout(location = 0) in vec2 v_uv;
layout(location = 1) in vec3 v_color;
layout(location = 2) in float v_gamma;
layout(location = 0) out vec4 out_color;
vec3 srgb_to_linear(vec3 c) {
    return mix(pow((c + 0.055) / 1.055, vec3(2.4)), c / 12.92,
               step(c, vec3(0.04045)));
}
vec3 linear_to_srgb(vec3 c) {
    return mix(1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055, c * 12.92,
               step(c, vec3(0.0031308)));
}
void main() {
    vec4 dst = subpassLoad(dst_color);
    vec4 texel = texture(atlas, v_uv);
    // Glyph boxes overlap; empty pixels must not bring back what
    // was there before the run.
    if (v_gamma > 1.5) {
        // Color glyph: premultiplied pixels of its own.
        if (texel.a == 0.0) discard;
        out_color = texel + dst * (1.0 - texel.a);
        return;
    }
    float cov = texel.r;
    if (cov == 0.0) discard;
    vec3 rgb;
    if (v_gamma < 0.5) {
        rgb = mix(dst.rgb, v_color, cov);
    } else {
        rgb = linear_to_srgb(mix(srgb_to_linear(dst.rgb), srgb_to_linear(v_color), cov));
    }
    out_color = vec4(rgb, cov + dst.a * (1.0 - cov));
}
