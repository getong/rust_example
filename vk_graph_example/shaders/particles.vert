#version 450
#extension GL_GOOGLE_include_directive : require
#include "common.glsl"
struct Particle { vec4 position; vec4 color; };
layout(set = 0, binding = 1, std430) readonly buffer Particles { Particle particles[]; };
layout(location = 0) out vec2 coordinate;
layout(location = 1) out vec3 color;
void main() {
    const vec2 corners[6] = vec2[](vec2(-1,-1), vec2(1,-1), vec2(1,1), vec2(-1,-1), vec2(1,1), vec2(-1,1));
    Particle particle = particles[gl_InstanceIndex];
    coordinate = corners[gl_VertexIndex];
    gl_Position = frame.view_projection * vec4(particle.position.xyz, 1);
    gl_Position.xy += coordinate * particle.position.w * vec2(frame.viewport.y / frame.viewport.x, 1) * 2.0;
    color = particle.color.rgb * frame.controls.z;
}
