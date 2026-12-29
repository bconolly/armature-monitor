// Shapes and compositing shared by the crab and prop shaders. Put before either.

fn sd_ellipse(p: vec2<f32>, c: vec2<f32>, r: vec2<f32>) -> f32 {
  return (length((p - c) / r) - 1.0) * min(r.x, r.y);
}

fn sd_capsule(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>, r: f32) -> f32 {
  let pa = p - a;
  let ba = b - a;
  let h = clamp(dot(pa, ba) / dot(ba, ba), 0.0, 1.0);
  return length(pa - ba * h) - r;
}

fn cover(d: f32, aa: f32) -> f32 {
  return 1.0 - smoothstep(-aa, aa, d);
}

// Source-over of a straight-alpha colour.
fn over(dst: vec4<f32>, rgb: vec3<f32>, a: f32) -> vec4<f32> {
  let oa = a + dst.a * (1.0 - a);
  let c = (rgb * a + dst.rgb * dst.a * (1.0 - a)) / max(oa, 0.00001);
  return vec4<f32>(c, oa);
}

// `p` seen by a part turned clockwise on screen by `a` around `s`.
fn turned(p: vec2<f32>, s: vec2<f32>, a: f32) -> vec2<f32> {
  let d = p - s;
  return s + vec2<f32>(d.x * cos(a) + d.y * sin(a), d.y * cos(a) - d.x * sin(a));
}

// A shape with an outline: outline first, then the fill inside it.
fn part(dst: vec4<f32>, d: f32, fill: vec3<f32>, ink: vec3<f32>, ow: f32, aa: f32) -> vec4<f32> {
  let outlined = over(dst, ink, cover(d - ow, aa));
  return over(outlined, fill, cover(d, aa));
}
