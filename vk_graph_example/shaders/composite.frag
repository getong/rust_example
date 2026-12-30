#version 450
#extension GL_GOOGLE_include_directive : require
#include "common.glsl"
layout(set = 0, binding = 1) uniform sampler2D scene_image;
layout(set = 0, binding = 2) uniform sampler2D bloom_image;
layout(location = 0) in vec2 coordinate;
layout(location = 0) out vec4 output_color;
vec3 tonemap(vec3 color) {
    return clamp((color * (2.51 * color + 0.03)) / (color * (2.43 * color + 0.59) + 0.14), 0.0, 1.0);
}
void main() {
    vec2 centered = coordinate - 0.5;
    vec2 aberration = centered * dot(centered, centered) * frame.effects.z * 0.012;
    vec3 color;
    color.r = texture(scene_image, coordinate + aberration).r;
    color.g = texture(scene_image, coordinate).g;
    color.b = texture(scene_image, coordinate - aberration).b;
    color += texture(bloom_image, coordinate).rgb * frame.effects.y;
    color *= frame.effects.x;
    color *= 1.0 - 0.3 * smoothstep(0.15, 0.75, length(centered));
    color = tonemap(color);
    float dither = fract(sin(dot(gl_FragCoord.xy, vec2(12.9898, 78.233))) * 43758.5453) - 0.5;
    output_color = vec4(pow(color, vec3(1.0 / 2.2)) + dither / 255.0, 1);
}
