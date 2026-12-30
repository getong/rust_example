layout(set = 0, binding = 0, std140) uniform Frame {
    vec4 viewport;
    vec4 camera;
    vec4 effects;
    vec4 controls;
    mat4 view_projection;
} frame;

const float PI = 3.14159265359;
float hash11(float value) { return fract(sin(value * 127.1) * 43758.5453); }
float hash21(vec2 value) { return fract(sin(dot(value, vec2(127.1, 311.7))) * 43758.5453); }
float noise3(vec3 point) {
    vec3 cell = floor(point);
    vec3 part = fract(point);
    part = part * part * (3.0 - 2.0 * part);
    float seed = dot(cell, vec3(1.0, 57.0, 113.0));
    return mix(mix(mix(hash11(seed), hash11(seed + 1.0), part.x),
                   mix(hash11(seed + 57.0), hash11(seed + 58.0), part.x), part.y),
               mix(mix(hash11(seed + 113.0), hash11(seed + 114.0), part.x),
                   mix(hash11(seed + 170.0), hash11(seed + 171.0), part.x), part.y), part.z);
}
float fbm(vec3 point) {
    float value = 0.0;
    float amplitude = 0.5;
    for (int octave = 0; octave < 5; ++octave) {
        value += amplitude * noise3(point);
        point = point * 2.03 + vec3(11.2, 5.7, 3.4);
        amplitude *= 0.5;
    }
    return value;
}
vec3 palette(float phase) {
    return 0.52 + 0.48 * cos(6.28318 * (vec3(0.0, 0.33, 0.67) + phase));
}
vec3 cameraPosition() {
    return frame.camera.z * vec3(cos(frame.camera.y) * sin(frame.camera.x),
        sin(frame.camera.y), cos(frame.camera.y) * cos(frame.camera.x));
}
vec3 cameraRay(vec2 screen) {
    vec3 origin = cameraPosition();
    vec3 forward = normalize(-origin);
    vec3 right = normalize(cross(forward, vec3(0, 1, 0)));
    vec3 up = cross(right, forward);
    return normalize(forward + 0.58 * (right * screen.x - up * screen.y));
}
