#version 450
#extension GL_GOOGLE_include_directive : require
#include "common.glsl"
layout(location = 0) in vec3 position;
layout(location = 1) in vec3 normal;
layout(location = 0) out vec3 world_position;
layout(location = 1) out vec3 world_normal;
layout(location = 2) flat out vec2 material;
void main() {
    float column = float(gl_InstanceIndex % 7);
    float row = float(gl_InstanceIndex / 7);
    float time = frame.viewport.z;
    vec3 center = vec3((column - 3.0) * 0.83, (row - 3.0) * 0.65 + 0.25, sin(column * 0.7 + row * 0.5 + time * 0.4) * 0.35);
    world_position = position * 0.28 + center;
    world_normal = normal;
    material = vec2(column / 6.0, row / 6.0);
    gl_Position = frame.view_projection * vec4(world_position, 1);
}
