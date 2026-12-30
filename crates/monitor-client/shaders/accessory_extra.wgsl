// Designer and Reader accessories. Appended after accessory.wgsl, so it uses crab.wgsl's helpers.
// Ids: 6 beret and brush, 7 book. Any other id draws nothing.

fn accessory_extra(o_in: vec4<f32>, p: vec2<f32>, held: vec2<f32>, id: f32, accent: vec3<f32>, ink: vec3<f32>, ow: f32, aa: f32) -> vec4<f32> {
  var o = o_in;
  if (id > 5.5 && id < 6.5) {
    // Beret tilted on top with a stalk, a brush in the right claw with a paint-dipped tip.
    var beret = sd_ellipse(p, vec2<f32>(0.46, 0.3), vec2<f32>(0.2, 0.075));
    o = part(o, beret, accent, ink, ow, aa);
    o = part(o, length(p - vec2<f32>(0.5, 0.215)) - 0.022, accent * 0.8, ink, ow, aa);
    let wood = vec3<f32>(0.6, 0.42, 0.25);
    o = part(o, sd_capsule(held, vec2<f32>(0.9, 0.34), vec2<f32>(0.82, 0.1), 0.017), wood, ink, ow, aa);
    o = part(o, sd_capsule(held, vec2<f32>(0.82, 0.1), vec2<f32>(0.8, 0.04), 0.03), accent, ink, ow, aa);
  } else if (id > 6.5 && id < 7.5) {
    // Open book held at the front: two pages with a spine and a few text lines.
    let c = vec2<f32>(0.5, 0.86);
    let left = sd_ellipse(p, c - vec2<f32>(0.1, 0.0), vec2<f32>(0.11, 0.075));
    let right = sd_ellipse(p, c + vec2<f32>(0.1, 0.0), vec2<f32>(0.11, 0.075));
    o = part(o, min(left, right), accent, ink, ow, aa);
    o = over(o, ink, cover(sd_capsule(p, c - vec2<f32>(0.0, 0.07), c + vec2<f32>(0.0, 0.07), 0.008), aa));
    for (var k = 0; k < 2; k = k + 1) {
      let y = c.y - 0.02 + f32(k) * 0.035;
      let l = sd_capsule(p, vec2<f32>(0.4, y), vec2<f32>(0.46, y), 0.005);
      let r = sd_capsule(p, vec2<f32>(0.54, y), vec2<f32>(0.6, y), 0.005);
      o = over(o, ink, 0.7 * cover(min(l, r), aa));
    }
  }
  return o;
}
