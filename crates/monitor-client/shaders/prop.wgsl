// What each crab holds or has over its head. One instance per prop, drawn as signed-distance
// shapes in its own square. common.wgsl and the palette's colour constants come before this.
// Every shape is outlined in the rim colour, so it reads against the stage.
// Ids: 1 thought dots, 2 book, 3 book under a lens, 4 terminal, 5 page and pencil,
// 6 hatchling, 7 alert, 8 bell, 9 "z".

struct Instance {
  @location(0) rect: vec4<f32>,  // left, top, right, bottom in clip space
  @location(1) look: vec4<f32>,  // x: shape id, y: loop position (0 to 1), z: turn in radians
  @location(2) shift: vec4<f32>, // xy: offset of a held tool, in prop widths
};

struct Varying {
  @builtin(position) pos: vec4<f32>,
  @location(0) uv: vec2<f32>,    // 0..1, y down
  @location(1) look: vec4<f32>,
  @location(2) shift: vec4<f32>,
};

const RIM: f32 = 0.05;
const TAU: f32 = 6.2831853;

@vertex
fn vs_main(@builtin(vertex_index) i: u32, inst: Instance) -> Varying {
  let c = vec2<f32>(f32(i & 1u), f32(i >> 1u));
  var out: Varying;
  out.pos = vec4<f32>(mix(inst.rect.x, inst.rect.z, c.x), mix(inst.rect.y, inst.rect.w, c.y), 0.0, 1.0);
  out.uv = c;
  out.look = inst.look;
  out.shift = inst.shift;
  return out;
}

fn sd_box(p: vec2<f32>, c: vec2<f32>, half: vec2<f32>) -> f32 {
  let d = abs(p - c) - half;
  return length(max(d, vec2<f32>(0.0))) + min(max(d.x, d.y), 0.0);
}

// Distance outside the line from `a` to `b`, to the left of its direction.
fn edge(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
  let d = normalize(b - a);
  return dot(p - a, vec2<f32>(d.y, -d.x));
}

fn prop_part(o: vec4<f32>, d: f32, fill: vec3<f32>, aa: f32) -> vec4<f32> {
  return part(o, d, fill, PROP_RIM, RIM, aa);
}

fn stroke(o: vec4<f32>, p: vec2<f32>, a: vec2<f32>, b: vec2<f32>, r: f32, c: vec3<f32>, aa: f32) -> vec4<f32> {
  return over(o, c, cover(sd_capsule(p, a, b, r), aa));
}

fn dots(p: vec2<f32>, phase: f32, aa: f32) -> vec4<f32> {
  var o = vec4<f32>(0.0);
  var centres = array<vec2<f32>, 3>(vec2<f32>(0.15, 0.82), vec2<f32>(0.37, 0.6), vec2<f32>(0.68, 0.3));
  var radii = array<f32, 3>(0.08, 0.12, 0.2);
  for (var k = 0; k < 3; k = k + 1) {
    let r = radii[k] * (1.0 + 0.18 * sin(TAU * (phase - f32(k) / 6.0)));
    o = prop_part(o, length(p - centres[k]) - r, PROP_PAPER, aa);
  }
  return o;
}

// `p` folded onto the left half, for shapes whose two sides are one side mirrored.
fn mirrored(p: vec2<f32>) -> vec2<f32> {
  return vec2<f32>(0.5 - abs(p.x - 0.5), p.y);
}

// One page of an open book, the left one; the right is its mirror. The outer corners stand
// higher than the spine, so the book reads by its outline.
fn leaf(p: vec2<f32>) -> f32 {
  let q = mirrored(p);
  let outer_top = vec2<f32>(0.04, 0.16);
  let spine_top = vec2<f32>(0.5, 0.38);
  let spine_base = vec2<f32>(0.5, 0.82);
  let outer_base = vec2<f32>(0.04, 0.62);
  return max(max(edge(q, outer_top, spine_top), edge(q, spine_top, spine_base)),
             max(edge(q, spine_base, outer_base), edge(q, outer_base, outer_top)));
}

// A wide open book; `turn` (0 to 1) sweeps the right page over to the left.
fn book(p: vec2<f32>, turn: f32, aa: f32) -> vec4<f32> {
  var o = prop_part(vec4<f32>(0.0), leaf(p - vec2<f32>(0.0, 0.11)), PROP_ACCENT, aa);
  o = prop_part(o, leaf(p), PROP_PAPER, aa);
  o = stroke(o, p, vec2<f32>(0.5, 0.38), vec2<f32>(0.5, 0.84), 0.03, PROP_INK, aa);
  for (var k = 0; k < 2; k = k + 1) {
    let y = f32(k) * 0.17;
    o = stroke(o, p, vec2<f32>(0.14, 0.34 + y), vec2<f32>(0.38, 0.46 + y), 0.025, PROP_INK, aa);
    o = stroke(o, p, vec2<f32>(0.62, 0.46 + y), vec2<f32>(0.86, 0.34 + y), 0.025, PROP_INK, aa);
  }
  if (turn > 0.0 && turn < 1.0) {
    let w = 0.4 * (1.0 - 2.0 * turn);
    let page = sd_box(p, vec2<f32>(0.5 + w / 2.0, 0.52), vec2<f32>(abs(w) / 2.0, 0.22));
    o = part(o, page, PROP_PAPER, PROP_INK, 0.025, aa);
  }
  return o;
}

// Searching: a large magnifier standing over a book lying open and flat.
fn lens(p: vec2<f32>, aa: f32) -> vec4<f32> {
  var o = prop_part(vec4<f32>(0.0), sd_box(p, vec2<f32>(0.36, 0.83), vec2<f32>(0.3, 0.09)), PROP_PAPER, aa);
  o = stroke(o, p, vec2<f32>(0.36, 0.75), vec2<f32>(0.36, 0.91), 0.025, PROP_INK, aa);
  let c = vec2<f32>(0.4, 0.34);
  o = prop_part(o, sd_capsule(p, c + vec2<f32>(0.2, 0.2), vec2<f32>(0.87, 0.81), 0.085), PROP_ACCENT, aa);
  let glass = length(p - c) - 0.27;
  o = prop_part(o, abs(glass) - 0.065, PROP_ACCENT, aa);
  return over(o, PROP_RIM, 0.35 * cover(glass + 0.065, aa));
}

fn terminal(p: vec2<f32>, phase: f32, aa: f32) -> vec4<f32> {
  var o = prop_part(vec4<f32>(0.0), sd_box(p, vec2<f32>(0.5, 0.56), vec2<f32>(0.42, 0.34)), PROP_SCREEN, aa);
  o = over(o, PROP_RIM, cover(sd_box(p, vec2<f32>(0.5, 0.27), vec2<f32>(0.42, 0.05)), aa));
  o = stroke(o, p, vec2<f32>(0.18, 0.44), vec2<f32>(0.3, 0.54), 0.035, PROP_CODE, aa);
  o = stroke(o, p, vec2<f32>(0.3, 0.54), vec2<f32>(0.18, 0.64), 0.035, PROP_CODE, aa);
  o = stroke(o, p, vec2<f32>(0.42, 0.54), vec2<f32>(0.76, 0.54), 0.025, PROP_RIM, aa);
  o = stroke(o, p, vec2<f32>(0.18, 0.77), vec2<f32>(0.55, 0.77), 0.025, PROP_RIM, aa);
  if (phase < 0.5) {
    o = over(o, PROP_ACCENT, cover(sd_box(p, vec2<f32>(0.68, 0.76), vec2<f32>(0.05, 0.07)), aa));
  }
  return o;
}

// A sheet whose lines appear one after another, and the pencil writing them.
fn page(p: vec2<f32>, drawn: f32, shift: vec2<f32>, turn: f32, aa: f32) -> vec4<f32> {
  var o = prop_part(vec4<f32>(0.0), sd_box(p, vec2<f32>(0.42, 0.55), vec2<f32>(0.3, 0.38)), PROP_PAPER, aa);
  for (var k = 0; k < 3; k = k + 1) {
    let done = clamp(drawn * 3.0 - f32(k), 0.0, 1.0);
    if (done > 0.0) {
      let a = vec2<f32>(0.21, 0.34 + f32(k) * 0.2);
      o = stroke(o, p, a, a + vec2<f32>(0.4 * done, 0.0), 0.03, PROP_INK, aa);
    }
  }
  let tip = vec2<f32>(0.56, 0.68);
  let q = turned(p - shift, tip, turn);
  let end = vec2<f32>(0.86, 0.18);
  let neck = mix(tip, end, 0.25);
  o = prop_part(o, sd_capsule(q, neck, end, 0.08), PROP_ACCENT, aa);
  return stroke(o, q, tip, neck, 0.035, PROP_INK, aa);
}

// A tiny new crab: two pincers held high, well apart, so it reads by its outline.
fn hatchling(p: vec2<f32>, phase: f32, aa: f32) -> vec4<f32> {
  let q = p + vec2<f32>(0.0, 0.05 * sin(TAU * phase));
  let m = mirrored(q);
  var o = vec4<f32>(0.0);
  let legs = min(sd_capsule(m, vec2<f32>(0.34, 0.76), vec2<f32>(0.12, 0.9), 0.04),
                 sd_capsule(m, vec2<f32>(0.4, 0.8), vec2<f32>(0.3, 0.95), 0.04));
  o = prop_part(o, min(legs, sd_capsule(m, vec2<f32>(0.34, 0.66), vec2<f32>(0.17, 0.34), 0.045)), PROP_ACCENT, aa);
  // Each pincer is a ball with a notch cut into its top.
  let notch = sd_capsule(m, vec2<f32>(0.19, 0.26), vec2<f32>(0.24, 0.06), 0.045);
  o = prop_part(o, max(length(m - vec2<f32>(0.17, 0.26)) - 0.15, -notch), PROP_ACCENT, aa);
  o = prop_part(o, sd_ellipse(q, vec2<f32>(0.5, 0.7), vec2<f32>(0.26, 0.19)), PROP_ACCENT, aa);
  let eyes = length(m - vec2<f32>(0.4, 0.5)) - 0.09;
  o = part(o, eyes, PROP_PAPER, PROP_INK, 0.03, aa);
  return over(o, PROP_INK, cover(length(m - vec2<f32>(0.4, 0.51)) - 0.04, aa));
}

// A warning triangle with "!", swelling as it pops.
fn alert(p: vec2<f32>, pop: f32, aa: f32) -> vec4<f32> {
  let c = vec2<f32>(0.5, 0.56);
  let q = c + (p - c) / (1.0 + 0.1 * pop);
  let top = vec2<f32>(0.5, 0.14);
  let right = vec2<f32>(0.88, 0.82);
  let left = vec2<f32>(0.12, 0.82);
  let tri = max(edge(q, top, right), max(edge(q, right, left), edge(q, left, top)));
  var o = part(vec4<f32>(0.0), tri, PROP_SCREEN, PROP_ALERT, 0.08, aa);
  o = stroke(o, q, vec2<f32>(0.5, 0.38), vec2<f32>(0.5, 0.58), 0.05, PROP_ALERT, aa);
  return over(o, PROP_ALERT, cover(length(q - vec2<f32>(0.5, 0.71)) - 0.055, aa));
}

fn bell(p: vec2<f32>, turn: f32, aa: f32) -> vec4<f32> {
  let q = turned(p, vec2<f32>(0.5, 0.15), turn);
  var o = prop_part(vec4<f32>(0.0), length(q - vec2<f32>(0.5, 0.82)) - 0.08, PROP_ACCENT, aa);
  let dome = sd_capsule(q, vec2<f32>(0.5, 0.36), vec2<f32>(0.5, 0.56), 0.22);
  let body = min(max(dome, q.y - 0.68), sd_box(q, vec2<f32>(0.5, 0.68), vec2<f32>(0.32, 0.05)));
  o = prop_part(o, body, PROP_ACCENT, aa);
  return prop_part(o, length(q - vec2<f32>(0.5, 0.13)) - 0.05, PROP_ACCENT, aa);
}

fn zed_shape(p: vec2<f32>, c: vec2<f32>, r: f32) -> f32 {
  let a = c + vec2<f32>(-r, -r);
  let b = c + vec2<f32>(r, -r);
  let d = c + vec2<f32>(-r, r);
  let e = c + vec2<f32>(r, r);
  return min(sd_capsule(p, a, b, r * 0.25), min(sd_capsule(p, b, d, r * 0.25), sd_capsule(p, d, e, r * 0.25)));
}

// Two letters drifting up and to the right.
fn zeds(p: vec2<f32>, float_by: f32, aa: f32) -> vec4<f32> {
  let q = p - vec2<f32>(0.1, -0.14) * float_by;
  let d = min(zed_shape(q, vec2<f32>(0.3, 0.66), 0.2), zed_shape(q, vec2<f32>(0.68, 0.34), 0.13));
  return over(vec4<f32>(0.0), PROP_RIM, cover(d, aa));
}

@fragment
fn fs_main(v: Varying) -> @location(0) vec4<f32> {
  let p = v.uv;
  let aa = max(fwidth(p.x), 0.0005);
  let id = i32(v.look.x + 0.5);
  let phase = v.look.y;
  if (id == 1) { return dots(p, phase, aa); }
  if (id == 2) { return book(p, phase, aa); }
  if (id == 3) { return lens(p, aa); }
  if (id == 4) { return terminal(p, phase, aa); }
  if (id == 5) { return page(p, phase, v.shift.xy, v.look.z, aa); }
  if (id == 6) { return hatchling(p, phase, aa); }
  if (id == 7) { return alert(p, phase, aa); }
  if (id == 8) { return bell(p, v.look.z, aa); }
  if (id == 9) { return zeds(p, phase, aa); }
  return vec4<f32>(0.0);
}
