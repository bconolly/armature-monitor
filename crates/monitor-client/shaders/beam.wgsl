// The beam from a writing crab to the code panel: a thin quad along the line, grown by `reveal`
// and cut into dashes that slide with `phase`. Only numbers reach this file.

struct Beam {
  @location(0) line: vec4<f32>,    // x0, y0, x1, y1 in clip space
  @location(1) shape: vec4<f32>,   // half-thickness vector, reveal (0 to 1), dash phase
  @location(2) colour: vec4<f32>,
  @location(3) dashes: vec4<f32>,  // x: dash count, 0 for a solid line
};

struct Varying {
  @builtin(position) pos: vec4<f32>,
  @location(0) uv: vec2<f32>,      // x: distance along the full line (0 to 1), y: -1 to 1 across
  @location(1) colour: vec4<f32>,
  @location(2) dashes: f32,
  @location(3) phase: f32,
};

@vertex
fn vs_main(@builtin(vertex_index) i: u32, b: Beam) -> Varying {
  // Triangle strip along the line: start-left, start-right, end-left, end-right.
  let along = f32(i >> 1u) * b.shape.z;
  let side = f32(i & 1u) * 2.0 - 1.0;
  let centre = mix(b.line.xy, b.line.zw, along);
  var out: Varying;
  out.pos = vec4<f32>(centre + b.shape.xy * side, 0.0, 1.0);
  out.uv = vec2<f32>(along, side);
  out.colour = b.colour;
  out.dashes = b.dashes.x;
  out.phase = b.shape.w;
  return out;
}

@fragment
fn fs_main(v: Varying) -> @location(0) vec4<f32> {
  var a = 1.0 - smoothstep(0.5, 1.0, abs(v.uv.y));
  if (v.dashes > 0.5) {
    let d = fract(v.uv.x * v.dashes - v.phase);
    a = a * smoothstep(0.0, 0.08, d) * (1.0 - smoothstep(0.55, 0.65, d));
  }
  return vec4<f32>(v.colour.rgb, v.colour.a * a);
}
