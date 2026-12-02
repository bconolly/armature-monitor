// Cel-shaded crab. One instance per crab; a quad is built from the vertex index and the crab is
// drawn as signed-distance shapes in the fragment stage. Only numbers reach this file.
// accessory.wgsl is appended to this file when the module is built.

struct Instance {
  @location(0) rect: vec4<f32>,   // left, top, right, bottom in clip space
  @location(1) body: vec4<f32>,
  @location(2) shade: vec4<f32>,
  @location(3) ink: vec4<f32>,
  @location(4) look: vec4<f32>,   // x: asleep (0 or 1), y: accessory id, z: glow (0 to 1)
  @location(5) accent: vec4<f32>, // accessory colour
};

struct Varying {
  @builtin(position) pos: vec4<f32>,
  @location(0) uv: vec2<f32>,     // 0..1, y down
  @location(1) body: vec4<f32>,
  @location(2) shade: vec4<f32>,
  @location(3) ink: vec4<f32>,
  @location(4) asleep: f32,
  @location(5) accessory: f32,
  @location(6) glow: f32,
  @location(7) accent: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) i: u32, inst: Instance) -> Varying {
  // Triangle strip: (0,0) (1,0) (0,1) (1,1).
  let c = vec2<f32>(f32(i & 1u), f32(i >> 1u));
  let x = mix(inst.rect.x, inst.rect.z, c.x);
  let y = mix(inst.rect.y, inst.rect.w, c.y);
  var out: Varying;
  out.pos = vec4<f32>(x, y, 0.0, 1.0);
  out.uv = c;
  out.body = inst.body;
  out.shade = inst.shade;
  out.ink = inst.ink;
  out.asleep = inst.look.x;
  out.accessory = inst.look.y;
  out.glow = inst.look.z;
  out.accent = inst.accent;
  return out;
}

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

// A shape with an ink outline: outline first, then the fill inside it.
fn part(dst: vec4<f32>, d: f32, fill: vec3<f32>, ink: vec3<f32>, ow: f32, aa: f32) -> vec4<f32> {
  let outlined = over(dst, ink, cover(d - ow, aa));
  return over(outlined, fill, cover(d, aa));
}

// Three flat tones, no gradient: highlight, body, shade.
fn cel(n: vec2<f32>, body: vec3<f32>, shade: vec3<f32>) -> vec3<f32> {
  let l = dot(n, normalize(vec2<f32>(-0.5, -0.85)));
  if (l > 0.55) { return mix(body, vec3<f32>(1.0), 0.28); }
  if (l > -0.2) { return body; }
  return shade;
}

@fragment
fn fs_main(v: Varying) -> @location(0) vec4<f32> {
  let p = v.uv;
  let aa = max(fwidth(p.x), 0.0005);
  let ow = 0.022;
  var o = vec4<f32>(0.0);

  // Halo behind a working crab, fading to nothing before the quad's edge.
  let halo = sd_ellipse(p, vec2<f32>(0.5, 0.56), vec2<f32>(0.49, 0.43));
  o = over(o, v.body.rgb, v.glow * 0.4 * (1.0 - smoothstep(-0.22, 0.0, halo)));

  // Legs, three a side, tucked under the shell.
  for (var k = 0; k < 3; k = k + 1) {
    let y = 0.62 + f32(k) * 0.1;
    let reach = 0.14 + f32(k) * 0.02;
    let dl = sd_capsule(p, vec2<f32>(0.3, y), vec2<f32>(0.3 - reach, y + 0.17), 0.022);
    let dr = sd_capsule(p, vec2<f32>(0.7, y), vec2<f32>(0.7 + reach, y + 0.17), 0.022);
    o = part(o, min(dl, dr), v.shade.rgb, v.ink.rgb, ow, aa);
  }

  // Arms and claws.
  let arm_l = sd_capsule(p, vec2<f32>(0.3, 0.5), vec2<f32>(0.16, 0.34), 0.03);
  let arm_r = sd_capsule(p, vec2<f32>(0.7, 0.5), vec2<f32>(0.84, 0.34), 0.03);
  o = part(o, min(arm_l, arm_r), v.shade.rgb, v.ink.rgb, ow, aa);
  let claw_c_l = vec2<f32>(0.14, 0.27);
  let claw_c_r = vec2<f32>(0.86, 0.27);
  let claw = min(sd_ellipse(p, claw_c_l, vec2<f32>(0.1, 0.11)), sd_ellipse(p, claw_c_r, vec2<f32>(0.1, 0.11)));
  let cc = select(claw_c_r, claw_c_l, p.x < 0.5);
  o = part(o, claw, cel((p - cc) / vec2<f32>(0.1, 0.11), v.body.rgb, v.shade.rgb), v.ink.rgb, ow, aa);

  // Shell.
  let sc = vec2<f32>(0.5, 0.6);
  let sr = vec2<f32>(0.34, 0.26);
  let shell = sd_ellipse(p, sc, sr);
  o = part(o, shell, cel((p - sc) / sr, v.body.rgb, v.shade.rgb), v.ink.rgb, ow, aa);

  // Eyes: open with a pupil when awake, a closed line when asleep.
  let el = vec2<f32>(0.41, 0.5);
  let er = vec2<f32>(0.59, 0.5);
  if (v.asleep > 0.5) {
    let lid = min(sd_capsule(p, el - vec2<f32>(0.05, 0.0), el + vec2<f32>(0.05, 0.0), 0.012),
                  sd_capsule(p, er - vec2<f32>(0.05, 0.0), er + vec2<f32>(0.05, 0.0), 0.012));
    o = over(o, v.ink.rgb, cover(lid, aa));
  } else {
    let eye = min(length(p - el), length(p - er)) - 0.062;
    o = part(o, eye, vec3<f32>(0.97), v.ink.rgb, ow * 0.8, aa);
    let pupil = min(length(p - el - vec2<f32>(0.0, 0.012)), length(p - er - vec2<f32>(0.0, 0.012))) - 0.03;
    o = over(o, v.ink.rgb, cover(pupil, aa));
  }
  return accessory(o, p, v.accessory, v.accent.rgb, v.ink.rgb, ow, aa);
}
