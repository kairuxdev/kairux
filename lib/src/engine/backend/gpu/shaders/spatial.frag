#version 450
// Fragment shader of the spatial pipelines: writes the flat
// color of the instance.
layout(location = 0) flat in vec4 in_color;
layout(location = 0) out vec4 out_color;
void main() {
    out_color = in_color;
}
