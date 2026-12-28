// SPDX-License-Identifier: MIT OR Apache-2.0
#version 450
layout(push_constant) uniform Push { uint frame; uint steps; uint checked_rows; };
layout(location = 0) out vec4 color;
void main() {
    uvec2 at = uvec2(gl_FragCoord.xy);
    // The first rows are known exactly, so that the program can check them.
    if (at.y < checked_rows) {
        color = vec4(at.x & 255u, at.y & 255u, frame & 255u, 255u) / 255.0;
        return;
    }
    // The rest is the same amount of work for every pixel: `steps` rounds.
    vec2 p = gl_FragCoord.xy / 270.0 - vec2(3.5, 2.0);
    vec3 sum = vec3(0.0);
    float time = float(frame) * 0.02;
    for (uint i = 0u; i < steps; i++) {
        p += 0.03 * vec2(sin(p.y * 1.7 + time), cos(p.x * 1.3 - time));
        sum += 0.5 + 0.5 * sin(p.xyx * vec3(1.0, 1.3, 0.7) + time);
    }
    color = vec4(pow(sum / float(steps), vec3(1.6)), 1.0);
}
