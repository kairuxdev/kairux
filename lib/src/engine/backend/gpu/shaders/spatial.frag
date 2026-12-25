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
layout(location = 4) in vec2 in_tex_coord;
layout(location = 0) out vec4 out_color;

struct Light {
    vec4 place; // xyz direction to it and 0, or place and range
    vec4 color;
};
layout(set = 0, binding = 0) uniform Lighting {
    vec4 view;    // xyz direction to the camera, w 1 if parallel
    vec4 ambient; // w number of lights
    Light lights[8];
    mat4 shadow_view; // from a place to the shadow map
    vec4 shadow;      // width of a texel, light with shadows or -1
} scene;
layout(set = 0, binding = 2) uniform sampler2DShadow shadow_map;
layout(set = 1, binding = 0) uniform sampler2D color_map; // sRGB: read as light
layout(set = 1, binding = 1) uniform sampler2D metal_rough_map; // green roughness, blue metal
layout(set = 1, binding = 2) uniform sampler2D normal_map;
layout(push_constant) uniform Maps {
    layout(offset = 72) uint used; // a bit for each map above
} maps;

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

// The normal tilted as the normal map says: red to the right of
// the picture, green to its top. Where the picture points on the
// surface comes from how the place and the texture coordinates
// change from pixel to pixel.
vec3 bumped(vec3 normal) {
    vec3 across = dFdx(in_position), down = dFdy(in_position);
    vec2 uv_across = dFdx(in_tex_coord), uv_down = dFdy(in_tex_coord);
    float area = uv_across.x * uv_down.y - uv_down.x * uv_across.y;
    vec3 right = (across * uv_down.y - down * uv_across.y) * sign(area);
    vec3 top = (across * uv_down.x - down * uv_across.x) * sign(area);
    right -= normal * dot(normal, right);
    float size = dot(right, right);
    if (area == 0.0 || size == 0.0) {
        return normal; // the picture has no direction here
    }
    right /= sqrt(size);
    vec3 up = cross(normal, right);
    up *= dot(up, top) < 0.0 ? -1.0 : 1.0;
    vec3 tilt = texture(normal_map, in_tex_coord).xyz * 2.0 - 1.0;
    return normalize(right * tilt.x + up * tilt.y + normal * tilt.z);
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

// Part of the light with shadows that reaches this place, from
// what a square of about five texels around it lets through.
float unshaded(vec3 normal, vec3 to_light) {
    // The square would touch the surface itself where the light
    // comes from the side. Its place is taken off the surface by
    // just enough: `reach` texels times the sine of the angle.
    const float reach = 3.0;
    float texel = scene.shadow.x;
    float facing = dot(normal, to_light);
    float off = reach * sqrt(max(1.0 - facing * facing, 0.0));
    vec3 place = in_position + texel * (normal * off + to_light * 0.5);
    vec3 at = (scene.shadow_view * vec4(place, 1.0)).xyz;
    at.xy = vec2(at.x, -at.y) * 0.5 + 0.5;
    if (any(lessThan(at.xy, vec2(0.0))) || any(greaterThan(at.xy, vec2(1.0)))) {
        return 1.0; // nothing is over it
    }
    at.z = clamp(at.z, 0.0, 1.0);
    // Nine reads that blend four comparisons each make a filter
    // without steps, a tent of five texels.
    vec2 size = vec2(textureSize(shadow_map, 0));
    vec2 texels = at.xy * size;
    vec2 base = floor(texels + 0.5);
    vec2 part = texels + 0.5 - base;
    base -= 0.5;
    vec2 weights[3] = vec2[3](4.0 - 3.0 * part, vec2(7.0), 1.0 + 3.0 * part);
    vec2 steps[3] = vec2[3]((3.0 - 2.0 * part) / weights[0] - 2.0,
        (3.0 + part) / weights[1], part / weights[2] + 2.0);
    float light = 0.0;
    for (int x = 0; x < 3; x++) {
        for (int y = 0; y < 3; y++) {
            vec2 spot = (base + vec2(steps[x].x, steps[y].y)) / size;
            light += weights[x].x * weights[y].y * textureLod(shadow_map, vec3(spot, at.z), 0.0);
        }
    }
    return light / 144.0;
}

void main() {
    bool pictured = (maps.used & 1u) != 0u;
    vec3 base = to_linear(in_surface.rgb);
    if (pictured) {
        base *= texture(color_map, in_tex_coord).rgb;
    }
    if (in_glow.w < 0.0) {
        out_color = vec4(pictured ? to_srgb(base) : in_surface.rgb, 1.0);
        return;
    }
    vec3 to_eye = scene.view.w > 0.5 ? scene.view.xyz : normalize(-in_position);
    vec3 normal = surface_normal(to_eye);
    vec3 surface = normal;
    if ((maps.used & 4u) != 0u) {
        normal = bumped(normal);
    }
    float n_v = max(dot(normal, to_eye), 1e-4);
    float metallic = in_surface.w;
    float roughness = in_glow.w;
    if ((maps.used & 2u) != 0u) {
        vec3 part = texture(metal_rough_map, in_tex_coord).rgb;
        roughness *= part.g;
        metallic *= part.b;
    }
    // A perfect mirror would hide lights, which have no size.
    roughness = max(roughness, 0.05);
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
        if (facing > 0.0 && i == int(scene.shadow.y)) {
            reach *= unshaded(surface, to_light);
        }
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
