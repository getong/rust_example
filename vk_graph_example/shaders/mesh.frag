#version 450
#extension GL_GOOGLE_include_directive : require
#include "common.glsl"
layout(location = 0) in vec3 world_position;
layout(location = 1) in vec3 world_normal;
layout(location = 2) flat in vec2 material;
layout(location = 0) out vec4 output_color;
void main() {
    vec3 normal = normalize(world_normal);
    vec3 view = normalize(cameraPosition() - world_position);
    float roughness = 0.08 + material.x * 0.83;
    float metallic = material.y;
    vec3 base = mix(vec3(0.035, 0.42, 0.65), vec3(0.75, 0.17, 0.26), material.y);
    vec3 reflectance = mix(vec3(0.04), base, metallic);
    vec3 color = base * vec3(0.025, 0.045, 0.075) + vec3(0.025, 0.05, 0.085) * max(normal.y, 0.0);
    for (int lightIndex = 0; lightIndex < 3; ++lightIndex) {
        float phase = frame.viewport.z * 0.35 + float(lightIndex) * 2.094;
        vec3 lightPosition = vec3(cos(phase) * 4.5, 3.0 + sin(phase * 1.5), 3.0 + sin(phase) * 2.0);
        vec3 lightDirection = normalize(lightPosition - world_position);
        vec3 halfDirection = normalize(view + lightDirection);
        float normalLight = max(dot(normal, lightDirection), 0.0);
        float normalView = max(dot(normal, view), 0.001);
        float normalHalf = max(dot(normal, halfDirection), 0.0);
        float alpha = roughness * roughness;
        float denominator = normalHalf * normalHalf * (alpha * alpha - 1.0) + 1.0;
        float distribution = alpha * alpha / max(PI * denominator * denominator, 0.0001);
        float geometryK = (roughness + 1.0) * (roughness + 1.0) / 8.0;
        float geometry = normalView / (normalView * (1.0 - geometryK) + geometryK)
            * normalLight / (normalLight * (1.0 - geometryK) + geometryK);
        vec3 fresnel = reflectance + (1.0 - reflectance) * pow(1.0 - max(dot(halfDirection, view), 0.0), 5.0);
        vec3 specular = distribution * geometry * fresnel / max(4.0 * normalView * normalLight, 0.001);
        vec3 lightColor = lightIndex == 0 ? vec3(8, 3, 2) : lightIndex == 1 ? vec3(1, 5, 9) : vec3(5, 1, 7);
        float attenuation = 6.0 / dot(lightPosition - world_position, lightPosition - world_position);
        color += ((1.0 - fresnel) * (1.0 - metallic) * base / PI + specular) * lightColor * normalLight * attenuation;
    }
    color += pow(1.0 - max(dot(normal, view), 0.0), 4.0) * vec3(0.08, 0.38, 0.7);
    output_color = vec4(color, 1);
}
