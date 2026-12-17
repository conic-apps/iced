// Capture what is behind a group at a smaller size, and blur it apart on each
// axis.
struct Blur {
    // The rectangle captured from the source, in the target's physical pixels.
    capture: vec4<f32>,
    // The source target's physical size.
    source_size: vec2<f32>,
    // The region of the blur texture in use, in its own pixels.
    region: vec2<f32>,
    // The whole blur texture, in its own pixels.
    frame: vec2<f32>,
    // The axis to blur along.
    direction: vec2<f32>,
    // The Gaussian standard deviation, in texels of the blur texture.
    sigma: f32,
    _padding0: f32,
    _padding1: f32,
    _padding2: f32,
}

@group(0) @binding(0) var u_sampler: sampler;
@group(0) @binding(1) var<uniform> u_blur: Blur;
@group(0) @binding(2) var u_texture_2d: texture_2d<f32>;

@fragment
fn fs_capture(input: VertexOutput) -> @location(0) vec4<f32> {
    let uv = (u_blur.capture.xy + input.uv * u_blur.capture.zw) / u_blur.source_size;

    return textureSample(u_texture_2d, u_sampler, uv);
}

@fragment
fn fs_blur(input: VertexOutput) -> @location(0) vec4<f32> {
    // Taps cover three standard deviations either way; the hardware's filtering
    // samples between texels, so nine taps an axis are enough to read as a
    // Gaussian.
    const TAPS: i32 = 8;

    let p = input.uv * u_blur.region;

    var color = vec4<f32>(0.0);
    var total = 0.0;

    for (var i = -TAPS; i <= TAPS; i = i + 1) {
        let x = f32(i) * 3.0 / f32(TAPS);
        let weight = exp(-0.5 * x * x);
        let along = f32(i) * (u_blur.sigma * 3.0 / f32(TAPS));
        // Stay on whole texels so filtering never reads outside the region.
        let at = clamp(
            p + u_blur.direction * along,
            vec2<f32>(0.5),
            u_blur.region - vec2<f32>(0.5)
        );

        color += textureSample(u_texture_2d, u_sampler, at / u_blur.frame) * weight;
        total += weight;
    }

    return color / total;
}
