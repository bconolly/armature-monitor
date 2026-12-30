// Accessories, drawn over the finished crab. Appended to crab.wgsl, so it uses its helpers.
// Ids: 1 scroll and glasses, 2 headset, 3 magnifier, 4 shield and visor, 5 wig and gavel.
// 0 draws nothing (the generic crab); 6 and 7 are in accessory_extra.wgsl.

fn ring(p: vec2<f32>, c: vec2<f32>, r: f32, w: f32) -> f32 {
  return abs(length(p - c) - r) - w;
}

// `held` is `p` as seen by whatever the right claw holds.
fn accessory(o_in: vec4<f32>, p: vec2<f32>, held: vec2<f32>, id: f32, accent: vec3<f32>, ink: vec3<f32>, ow: f32, aa: f32) -> vec4<f32> {
  var o = o_in;
  let el = vec2<f32>(0.41, 0.5);
  let er = vec2<f32>(0.59, 0.5);
  if (id < 0.5) {
    return o;
  }
  if (id < 1.5) {
    // Scroll in the left claw, round glasses on the eyes.
    o = part(o, sd_capsule(p, vec2<f32>(0.03, 0.31), vec2<f32>(0.25, 0.31), 0.04), accent, ink, ow, aa);
    o = part(o, min(length(p - vec2<f32>(0.03, 0.31)), length(p - vec2<f32>(0.25, 0.31))) - 0.045, accent * 0.85, ink, ow, aa);
    let lens = min(ring(p, el, 0.085, 0.011), ring(p, er, 0.085, 0.011));
    o = over(o, ink, cover(min(lens, sd_capsule(p, el + vec2<f32>(0.085, 0.0), er - vec2<f32>(0.085, 0.0), 0.009)), aa));
  } else if (id < 2.5) {
    // Headband over the shell, ear cups and a mic boom.
    let band = max(ring(p, vec2<f32>(0.5, 0.6), 0.36, 0.016), p.y - 0.58);
    o = part(o, band, accent, ink, ow, aa);
    let cups = min(sd_ellipse(p, vec2<f32>(0.15, 0.58), vec2<f32>(0.05, 0.085)), sd_ellipse(p, vec2<f32>(0.85, 0.58), vec2<f32>(0.05, 0.085)));
    o = part(o, cups, accent, ink, ow, aa);
    let boom = sd_capsule(p, vec2<f32>(0.15, 0.64), vec2<f32>(0.34, 0.8), 0.012);
    o = part(o, min(boom, length(p - vec2<f32>(0.34, 0.8)) - 0.028), accent, ink, ow * 0.8, aa);
  } else if (id < 3.5) {
    // Magnifier raised in the right claw.
    let c = vec2<f32>(0.8, 0.14);
    o = part(o, sd_capsule(held, c + vec2<f32>(0.07, 0.07), vec2<f32>(0.87, 0.3), 0.022), vec3<f32>(0.45, 0.3, 0.18), ink, ow, aa);
    o = over(o, accent, 0.45 * cover(length(held - c) - 0.1, aa));
    o = over(o, ink, cover(ring(held, c, 0.1, 0.014), aa));
  } else if (id < 4.5) {
    // Shield on the left claw, a visor band across the eyes.
    let sc = vec2<f32>(0.12, 0.38);
    o = part(o, sd_ellipse(p, sc, vec2<f32>(0.085, 0.12)), accent, ink, ow, aa);
    o = over(o, ink, cover(sd_capsule(p, sc - vec2<f32>(0.0, 0.07), sc + vec2<f32>(0.0, 0.07), 0.01), aa));
    let visor = sd_capsule(p, vec2<f32>(0.3, 0.5), vec2<f32>(0.7, 0.5), 0.055);
    o = over(o, accent, 0.55 * cover(visor, aa));
    o = over(o, ink, cover(abs(visor) - 0.008, aa));
  } else if (id < 5.5) {
    // Judge's wig of curls on top and at the sides, a gavel in the right claw.
    var wig = sd_ellipse(p, vec2<f32>(0.5, 0.31), vec2<f32>(0.11, 0.08));
    wig = min(wig, sd_ellipse(p, vec2<f32>(0.37, 0.34), vec2<f32>(0.08, 0.075)));
    wig = min(wig, sd_ellipse(p, vec2<f32>(0.63, 0.34), vec2<f32>(0.08, 0.075)));
    wig = min(wig, sd_ellipse(p, vec2<f32>(0.3, 0.46), vec2<f32>(0.05, 0.09)));
    wig = min(wig, sd_ellipse(p, vec2<f32>(0.7, 0.46), vec2<f32>(0.05, 0.09)));
    o = part(o, wig, accent, ink, ow, aa);
    let wood = vec3<f32>(0.55, 0.35, 0.2);
    o = part(o, sd_capsule(held, vec2<f32>(0.9, 0.3), vec2<f32>(0.9, 0.12), 0.018), wood, ink, ow, aa);
    o = part(o, sd_capsule(held, vec2<f32>(0.81, 0.1), vec2<f32>(0.97, 0.1), 0.05), wood * 1.15, ink, ow, aa);
  } else {
    o = accessory_extra(o, p, held, id, accent, ink, ow, aa);
  }
  return o;
}
