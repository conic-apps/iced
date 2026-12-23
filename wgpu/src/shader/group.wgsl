// Put a group's texture back onto its target, at an opacity and inside a
// rounded rectangle.
struct Composite {
    // The group's bounds, in the target's physical pixels.
    rect: vec4<f32>,
    // Where the texture is, in the target's physical pixels.
    source: vec4<f32>,
    // Corner radii, in physical pixels: top-left, top-right, bottom-right,
    // bottom-left.
    radii: vec4<f32>,
    // x = opacity, y = 1.0 when the texture spans `source` and 0.0 when it
    // spans the whole target.
    params: vec4<f32>,
    // Maps destination pixels back to the source pixels to sample.
    inverse: mat4x4<f32>,
}

@group(0) @binding(0) var u_sampler: sampler;
@group(0) @binding(1) var<uniform> u_composite: Composite;
@group(0) @binding(2) var u_texture_2d: texture_2d<f32>;

// The signed distance to a rounded box, negative inside it. The corners are
// read with `p` measured from the box's centre, negated: `p.x > 0.0` is the
// left side and `p.y > 0.0` the top one.
fn rounded_box_sdf(p: vec2<f32>, size: vec2<f32>, corners: vec4<f32>) -> f32 {
    var box_half = select(corners.yz, corners.xw, p.x > 0.0);
    var corner = select(box_half.y, box_half.x, p.y > 0.0);
    var q = abs(p) - size + corner;
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0))) - corner;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let source = (u_composite.inverse * vec4<f32>(input.position.xy, 0.0, 1.0)).xy;

    // The texture either covers the whole target (a group's own texture) or
    // just the rectangle it was captured from (a blurred backdrop).
    let uv = (source - u_composite.source.xy) / u_composite.source.zw;

    let color = textureSample(u_texture_2d, u_sampler, uv);

    let center = u_composite.rect.xy + u_composite.rect.zw * 0.5;
    let p = (center - source) * 2.0;
    let distance = rounded_box_sdf(
        p,
        u_composite.rect.zw,
        u_composite.radii * 2.0
    ) / 2.0;

    let mask = clamp(0.5 - distance, 0.0, 1.0);

    // The texture holds premultiplied color, so scaling every channel keeps it
    // premultiplied and the group is blended as one picture.
    return color * (u_composite.params.x * mask);
}
