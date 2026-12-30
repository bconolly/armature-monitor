// Cel-shaded crab. One instance per crab; a quad is built from the vertex index and the crab is
// drawn as signed-distance shapes in the fragment stage. Only numbers reach this file.
// common.wgsl and the core's reach and claw constants come before this.
// accessory.wgsl is appended to this file when the module is built.

struct Instance {
  @location(0) rect: vec4<f32>,   // left, top, right, bottom in clip space
  @location(1) body: vec4<f32>,
  @location(2) shade: vec4<f32>,
  @location(3) ink: vec4<f32>,
  @location(4) look: vec4<f32>,   // x: asleep (0 or 1), y: accessory id, z: glow (0 to 1)
  @location(5) accent: vec4<f32>, // accessory colour
  @location(6) pose: vec4<f32>,   // xy: pupil offset, z: left claw turn in radians
  @location(7) claw: vec4<f32>,   // right claw: xy centre, zw radii, already turned
};

struct Varying {
  @builtin(position) pos: vec4<f32>,
  @location(0) uv: vec2<f32>,     // 0..1, y down
  @location(1) body: vec4<f32>,
  @location(2) shade: vec4<f32>,
  @location(3) ink: vec4<f32>,
  @location(8) pose: vec4<f32>,
  @location(9) eyes: f32,
  @location(4) asleep: f32,
  @location(5) accessory: f32,
  @location(6) glow: f32,
  @location(7) accent: vec4<f32>,
  @location(10) claw: vec4<f32>,
};

// The quad is this much larger than the crab's square, and reaches ART_TOP above it and to
// ART_RIGHT, so a raised or pointing claw is not cut off.
const PAD: f32 = 0.05;

@vertex
fn vs_main(@builtin(vertex_index) i: u32, inst: Instance) -> Varying {
  // Triangle strip: (0,0) (1,0) (0,1) (1,1).
  let corner = vec2<f32>(-PAD, -ART_TOP);
  let c = mix(corner, vec2<f32>(ART_RIGHT, 1.0 + PAD), vec2<f32>(f32(i & 1u), f32(i >> 1u)));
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
  out.pose = inst.pose;
  out.claw = inst.claw;
  out.eyes = inst.look.w;
  return out;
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

  // Arms and claws, each turning around its shoulder.
  let shoulder_l = vec2<f32>(1.0 - SHOULDER.x, SHOULDER.y);
  let pl = turned(p, shoulder_l, v.pose.z);
  let arm_l = sd_capsule(pl, shoulder_l, vec2<f32>(0.16, 0.34), 0.03);
  // A stretched arm is thicker, so it still shows when the crab is small.
  let stretch = max(distance(v.claw.xy, SHOULDER) - distance(CLAW_REST, SHOULDER), 0.0);
  let arm_r = sd_capsule(p, SHOULDER, mix(SHOULDER, v.claw.xy, 0.8), 0.03 + 0.25 * stretch);
  o = part(o, min(arm_l, arm_r), v.shade.rgb, v.ink.rgb, ow, aa);
  let claw_c_l = vec2<f32>(1.0 - CLAW_REST.x, CLAW_REST.y);
  let claw = min(sd_ellipse(pl, claw_c_l, CLAW_R), sd_ellipse(p, v.claw.xy, v.claw.zw));
  let from_claw = select((p - v.claw.xy) / v.claw.zw, (pl - claw_c_l) / CLAW_R, p.x < 0.5);
  o = part(o, claw, cel(from_claw, v.body.rgb, v.shade.rgb), v.ink.rgb, ow, aa);

  // Shell.
  let sc = vec2<f32>(0.5, 0.6);
  let sr = vec2<f32>(0.34, 0.26);
  let shell = sd_ellipse(p, sc, sr);
  o = part(o, shell, cel((p - sc) / sr, v.body.rgb, v.shade.rgb), v.ink.rgb, ow, aa);

  // Eyes: open with a pupil when awake, a closed line when asleep.
  let el = vec2<f32>(0.41, 0.5);
  let er = vec2<f32>(0.59, 0.5);
  if (v.asleep > 0.5 || v.eyes < 0.4) {
    let lid = min(sd_capsule(p, el - vec2<f32>(0.05, 0.0), el + vec2<f32>(0.05, 0.0), 0.012),
                  sd_capsule(p, er - vec2<f32>(0.05, 0.0), er + vec2<f32>(0.05, 0.0), 0.012));
    o = over(o, v.ink.rgb, cover(lid, aa));
  } else {
    let lids = vec2<f32>(0.062, 0.062 * min(v.eyes, 1.0));
    let eye = min(sd_ellipse(p, el, lids), sd_ellipse(p, er, lids));
    o = part(o, eye, vec3<f32>(0.97), v.ink.rgb, ow * 0.8, aa);
    let look = vec2<f32>(0.0, 0.012) + v.pose.xy;
    let pupil = max(min(length(p - el - look), length(p - er - look)) - 0.03, eye);
    o = over(o, v.ink.rgb, cover(pupil, aa));
  }
  // Whatever the right claw holds goes where the claw goes.
  let held = p - (v.claw.xy - CLAW_REST);
  return accessory(o, p, held, v.accessory, v.accent.rgb, v.ink.rgb, ow, aa);
}
