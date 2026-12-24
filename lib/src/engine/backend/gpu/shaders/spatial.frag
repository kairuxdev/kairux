#version 450
// Fragment shader of the spatial pipelines: matte surfaces
// under the lights of the scene. Light adds up in linear
// values; the picture keeps sRGB ones like the rest of the UI.
layout(location = 0) flat in vec4 in_color;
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

void main() {
    vec3 to_eye = scene.view.w > 0.5 ? scene.view.xyz : normalize(-in_position);
    vec3 normal = surface_normal(to_eye);
    vec3 base = to_linear(in_color.rgb);
    vec3 light = scene.ambient.rgb * base;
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
            light += base * scene.lights[i].color.rgb * facing * reach;
        }
    }
    out_color = vec4(to_srgb(light), in_color.a);
}
