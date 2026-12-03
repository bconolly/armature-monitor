// The bench shelf: one flat, hard-edged rectangle, so its top edge is exactly where the layout
// puts it. Only numbers reach this file.

struct Shelf {
  @location(0) rect: vec4<f32>,    // left, top, right, bottom in clip space
  @location(1) colour: vec4<f32>,
};

struct Varying {
  @builtin(position) pos: vec4<f32>,
  @location(0) colour: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) i: u32, s: Shelf) -> Varying {
  // Triangle strip: (0,0) (1,0) (0,1) (1,1).
  let c = vec2<f32>(f32(i & 1u), f32(i >> 1u));
  var out: Varying;
  out.pos = vec4<f32>(mix(s.rect.x, s.rect.z, c.x), mix(s.rect.y, s.rect.w, c.y), 0.0, 1.0);
  out.colour = s.colour;
  return out;
}

@fragment
fn fs_main(v: Varying) -> @location(0) vec4<f32> {
  return v.colour;
}
