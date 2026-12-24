#version 450
// Fragment shader of the spatial pipelines: metal and
// roughness surfaces under the lights of the scene. Light adds
// up in linear values; the picture keeps sRGB ones like the
// rest of the UI.
layout(location = 0) flat in vec4 in_surface; // color, metallic
layout(location = 3) flat in vec4 in_glow; // emissive, roughness (< 0 unlit)
// Relative to the camera.
layout(location = 1) in vec3 in_position;
layout(location = 2) in vec3 in_normal;
layout(location = 0) out vec4 out_color;

struct Light {
    vec4 place; // xyz direction to it and 0, or place and range
    vec4 color;
};
layout(set = 0, binding = 0) uniform Lighting {
    vec4 view;    // xyz direction to the camera, w 1 if parallel
    vec4 ambient; // w number of lights
    Light lights[8];
} scene;

vec3 to_linear(vec3 c) {
    return mix(c / 12.92, pow((c + 0.055) / 1.055, vec3(2.4)), greaterThan(c, vec3(0.04045)));
}

vec3 to_srgb(vec3 c) {
    c = clamp(c, 0.0, 1.0);
    return mix(c * 12.92, 1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055, greaterThan(c, vec3(0.0031308)));
}

// Of the triangle itself when the mesh has no normals.
vec3 surface_normal(vec3 to_eye) {
    if (dot(in_normal, in_normal) > 0.0) {
        return normalize(in_normal);
    }
    vec3 flat_normal = normalize(cross(dFdx(in_position), dFdy(in_position)));
    // Only faces turned to the camera are drawn.
    return dot(flat_normal, to_eye) < 0.0 ? -flat_normal : flat_normal;
}

// Part of the light from all sides that a surface mirrors:
// scale and offset of its reflectance. Fit to the integral of
// the equations below, within 0.05 but for grazing views; the
// tests compute that integral.
vec2 ambient_mirror(float r, float n) {
    float lost = exp(-2.997 + r * (4.415 + r * (-8.549 + 5.212 * r))
        + n * (-5.179 + n * (-5.908 + 3.104 * n))
        + r * n * (22.483 - 11.806 * r - 1.159 * n));
    float edge = exp(0.063 - 2.482 * r - 3.291 * n - 2.185 * r * r
        + 6.394 * r * n - 8.814 * n * n);
    return vec2(max(1.0 - lost - edge, 0.0), edge);
}

void main() {
    if (in_glow.w < 0.0) {
        out_color = vec4(in_surface.rgb, 1.0);
        return;
    }
    vec3 to_eye = scene.view.w > 0.5 ? scene.view.xyz : normalize(-in_position);
    vec3 normal = surface_normal(to_eye);
    float n_v = max(dot(normal, to_eye), 1e-4);
    vec3 base = to_linear(in_surface.rgb);
    float metallic = in_surface.w;
    // A perfect mirror would hide lights, which have no size.
    float roughness = max(in_glow.w, 0.05);
    float alpha = roughness * roughness;
    float alpha2 = alpha * alpha;
    // Reflectance seen head-on; the rest is spread by the
    // surface, except in metals.
    const float plastic = 0.04;
    vec3 mirror = mix(vec3(plastic), base, metallic);
    vec3 spread = base * (1.0 - metallic);
    vec2 fit = ambient_mirror(roughness, n_v);
    vec3 mirrored = mirror * fit.x + fit.y;
    vec3 light = scene.ambient.rgb * (spread * (1.0 - plastic * fit.x - fit.y) + mirrored) + to_linear(in_glow.rgb);
    for (int i = 0; i < int(scene.ambient.w); i++) {
        vec4 place = scene.lights[i].place;
        vec3 to_light = place.xyz;
        float reach = 1.0;
        if (place.w > 0.0) {
            to_light -= in_position;
            float square = dot(to_light, to_light);
            float part = square / (place.w * place.w);
            float window = clamp(1.0 - part * part, 0.0, 1.0);
            reach = window * window / max(square, 1e-4);
            to_light /= sqrt(max(square, 1e-12));
        }
        float facing = dot(normal, to_light);
        if (facing > 0.0 && reach > 0.0) {
            // Cook-Torrance with GGX, times pi: a light of 1
            // shows a white matte surface as white.
            vec3 half_way = normalize(to_light + to_eye);
            float n_h = max(dot(normal, half_way), 0.0);
            float v_h = clamp(dot(to_eye, half_way), 0.0, 1.0);
            float d = n_h * n_h * (alpha2 - 1.0) + 1.0;
            float spot = alpha2 / (d * d);
            float shade = 0.5 / (facing * sqrt(n_v * n_v * (1.0 - alpha2) + alpha2)
                + n_v * sqrt(facing * facing * (1.0 - alpha2) + alpha2));
            float edge = pow(1.0 - v_h, 5.0);
            vec3 fresnel = mirror + (1.0 - mirror) * edge;
            vec3 answer = spread * (1.0 - plastic) * (1.0 - edge) + fresnel * spot * shade;
            light += answer * scene.lights[i].color.rgb * facing * reach;
        }
    }
    out_color = vec4(to_srgb(light), 1.0);
}
