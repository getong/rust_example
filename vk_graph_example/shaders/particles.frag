#version 450
layout(location = 0) in vec2 coordinate;
layout(location = 1) in vec3 color;
layout(location = 0) out vec4 output_color;
void main() {
    float radius = dot(coordinate, coordinate);
    if (radius > 1.0) discard;
    output_color = vec4(color * exp(-radius * 5.0), 0);
}
