// NV12 按 BT.709 有限范围采样。直接在浮窗或全屏区域做缩放和颜色转换。
@group(0) @binding(0) var luma: texture_2d<f32>;
@group(0) @binding(1) var chroma: texture_2d<f32>;
@group(0) @binding(2) var linear: sampler;
@group(0) @binding(3) var<uniform> view: vec4<f32>; // 宽、高、圆角半径、目标是否自动做 sRGB 转换

struct Vertex {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn fullscreen(@builtin(vertex_index) index: u32) -> Vertex {
    let corners = array(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
    let p = corners[index];
    return Vertex(vec4(p, 0.0, 1.0), p * vec2(0.5, -0.5) + vec2(0.5));
}

@fragment
fn convert(pixel: Vertex) -> @location(0) vec4<f32> {
    let y = (textureSample(luma, linear, pixel.uv).x * 255.0 - 16.0) / 219.0;
    let uv = (textureSample(chroma, linear, pixel.uv).xy * 255.0 - vec2(128.0)) / 224.0;
    var rgb = clamp(vec3(y + 1.5748 * uv.y, y - 0.187324 * uv.x - 0.468124 * uv.y, y + 1.8556 * uv.x), vec3(0.0), vec3(1.0));
    if view.w > 0.5 {
        rgb = select(rgb / 12.92, pow((rgb + vec3(0.055)) / 1.055, vec3(2.4)), rgb > vec3(0.04045));
    }
    let edge = min(pixel.uv, vec2(1.0) - pixel.uv) * view.xy;
    let d = view.z - length(max(vec2(view.z) - edge, vec2(0.0)));
    let alpha = select(1.0, clamp(d + 0.5, 0.0, 1.0), view.z > 0.0);
    return vec4(rgb * alpha, alpha);
}
