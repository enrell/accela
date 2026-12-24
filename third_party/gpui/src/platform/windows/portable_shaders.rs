//! accela patch: the shaders, for HLSL compilers that only know the basics.
//!
//! Without fxc.exe at build time the shaders are compiled at startup, and under Wine that means by
//! vkd3d-shader, which (in Wine 9) has no `StructuredBuffer`, no `SV_InstanceID`, no
//! `SV_ClipDistance` and no `atan2`. Everything else in our shaders it understands, so those four
//! are rewritten instead of keeping a second copy of a thousand lines:
//!
//! - instances live in a texture (see `InstanceBuffer`) and are put together by a generated function;
//! - they are drawn as a plain list of triangles, six vertices each, numbered by `SV_VertexID`;
//! - pixels are clipped in the fragment shader.
//!
//! Windows' own compiler never needs this.

use collections::HashMap;

/// `RGBA32_UINT` texels per row of the instance texture.
pub(crate) const INSTANCE_TEXTURE_WIDTH: usize = 1024;

pub(crate) const VERTICES_PER_INSTANCE: u32 = 6;

const PREAMBLE: &str = "
Texture2D<uint4> t_instances: register(t1);

uint4 instance_texel(uint index) {
    return t_instances.Load(int3(index % WIDTH, index / WIDTH, 0));
}

// Two triangles out of the four corners of a triangle strip: 0 1 2, 2 1 3.
uint strip_vertex(uint index) {
    uint corner = index % 6u;
    return corner < 3u ? corner : (corner == 3u ? 2u : (corner == 4u ? 1u : 3u));
}

// Only used for points mirrored into one quadrant: both arguments are positive.
float arc_tangent(float y, float x) {
    float ratio = min(x, y) / max(max(x, y), 0.0001);
    float angle = ratio * (0.97239411 - 0.19194795 * ratio * ratio);
    return y > x ? 1.57079633 - angle : angle;
}
";

pub(crate) fn rewrite(source: &str) -> String {
    let structs = parse_structs(source);
    let mut output = PREAMBLE.replace("WIDTH", &format!("{INSTANCE_TEXTURE_WIDTH}u"));
    // (buffer, its accessor), to replace the uses once all the declarations are known.
    let mut buffers = Vec::new();
    for line in source.lines() {
        if let Some((element, name)) = parse_buffer_declaration(line) {
            output.push_str(&accessor(element, name, &structs));
            buffers.push(name);
        } else if let Some((signature, instance_id)) = line
            .strip_suffix(": SV_InstanceID) {")
            .and_then(|line| line.rsplit_once(" uint "))
        {
            let signature = signature
                .trim_end_matches(',')
                .replace("vertex_id: SV_VertexID", "list_vertex: SV_VertexID");
            output.push_str(&format!(
                "{signature}) {{\n    uint vertex_id = strip_vertex(list_vertex);\n    \
                 uint {instance_id} = list_vertex / 6u;\n"
            ));
        } else {
            output.push_str(line);
            output.push('\n');
        }
    }
    for name in buffers {
        output = output.replace(&format!("{name}["), &format!("{name}_at["));
    }
    clip_in_fragment_shaders(&index_to_call(&output)).replace("atan2(", "arc_tangent(")
}

/// `StructuredBuffer<Quad> quads: register(t1);` -> `("Quad", "quads")`
fn parse_buffer_declaration(line: &str) -> Option<(&str, &str)> {
    let (element, rest) = line.strip_prefix("StructuredBuffer<")?.split_once('>')?;
    Some((element, rest.trim().split_once(':')?.0))
}

type Structs<'a> = HashMap<&'a str, Vec<Field<'a>>>;

struct Field<'a> {
    ty: &'a str,
    name: &'a str,
    /// More than one for an array.
    count: usize,
}

fn parse_structs(source: &str) -> Structs<'_> {
    source
        .split("\nstruct ")
        .skip(1)
        .filter_map(|definition| {
            let (name, rest) = definition.split_once('{')?;
            let (body, _) = rest.split_once('}')?;
            let fields = body
                .lines()
                .filter_map(|line| line.split("//").next()?.trim().strip_suffix(';'))
                // Shader inputs and outputs have semantics and are never read from a buffer.
                .filter(|field| !field.contains(':'))
                .filter_map(|field| {
                    let (ty, name) = field.split_once(' ')?;
                    let (name, count) = match name.trim_end_matches(']').split_once('[') {
                        Some((name, count)) => (name, count.parse().ok()?),
                        None => (name, 1),
                    };
                    Some(Field { ty, name, count })
                })
                .collect();
            Some((name.trim(), fields))
        })
        .collect()
}

/// Reads an element out of consecutive texels. Fields are packed without padding, like the
/// `repr(C)` structs on the other side.
fn accessor(element: &str, name: &str, structs: &Structs) -> String {
    let mut assignments = String::new();
    let mut dwords = 0;
    assign_fields(element, "r", structs, &mut dwords, &mut assignments);
    let texels = dwords.div_ceil(4);
    let mut function = format!("{element} {name}_at(uint id) {{\n    {element} r;\n");
    for texel in 0..texels {
        function.push_str(&format!(
            "    uint4 t{texel} = instance_texel(id * {texels}u + {texel}u);\n"
        ));
    }
    function.push_str(&assignments);
    function.push_str("    return r;\n}\n");
    function
}

fn assign_fields(ty: &str, path: &str, structs: &Structs, dwords: &mut usize, output: &mut String) {
    let mut next = || {
        let dword = format!("t{}.{}", *dwords / 4, ["x", "y", "z", "w"][*dwords % 4]);
        *dwords += 1;
        dword
    };
    let value = match ty {
        "uint" => next(),
        "int" => format!("int({})", next()),
        "float" => format!("asfloat({})", next()),
        "int2" => format!("int2(uint2({}, {}))", next(), next()),
        "float2" => format!("asfloat(uint2({}, {}))", next(), next()),
        // Column by column in memory, row by row in the constructor.
        "float2x2" => {
            let [a, b, c, d] = [next(), next(), next(), next()];
            format!("float2x2(asfloat({a}), asfloat({c}), asfloat({b}), asfloat({d}))")
        }
        _ => {
            for field in structs.get(ty).into_iter().flatten() {
                for index in 0..field.count {
                    let subscript = if field.count > 1 {
                        format!("[{index}]")
                    } else {
                        String::new()
                    };
                    let path = format!("{path}.{}{subscript}", field.name);
                    assign_fields(field.ty, &path, structs, dwords, output);
                }
            }
            return;
        }
    };
    output.push_str(&format!("    {path} = {value};\n"));
}

/// `quads_at[quad_id]` -> `quads_at(quad_id)`
fn index_to_call(source: &str) -> String {
    let mut parts = source.split("_at[");
    let mut output = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        output.push_str("_at(");
        output.push_str(&part.replacen(']', ")", 1));
    }
    output
}

fn clip_in_fragment_shaders(source: &str) -> String {
    const DISTANCE: &str = "float4 clip_distance: TEXCOORD7;";
    let source = source.replace("float4 clip_distance: SV_ClipDistance;", DISTANCE);
    let mut output = String::with_capacity(source.len());
    // Whether the struct that is being copied is the input of a fragment shader, and whether
    // it already has a clip distance.
    let mut fragment_input = None;
    for line in source.lines() {
        if line.starts_with("struct ") && line.contains("FragmentInput ") {
            fragment_input = Some(false);
        } else if line.contains(DISTANCE) {
            fragment_input = fragment_input.map(|_| true);
        } else if line.starts_with("};") && fragment_input.take() == Some(false) {
            output.push_str(&format!("    {DISTANCE}\n"));
        }
        output.push_str(line);
        output.push('\n');
        if line.contains("FragmentInput input)") {
            output.push_str("    clip(input.clip_distance);\n");
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accessors_follow_the_layout_of_the_struct() {
        let source = "
struct Inner {
    // a comment; with a semicolon
    float2 at;
    float2x2 matrix;
};
struct Outer {
    uint id;
    Inner inner[2];
    int2 size;
};
struct Out {
    float4 position: SV_Position;
};
";
        let accessor = accessor("Outer", "outers", &parse_structs(source));
        // 1 + 2 * (2 + 4) + 2 = 15 dwords, 4 texels.
        assert!(accessor.contains("uint4 t3 = instance_texel(id * 4u + 3u);"));
        assert!(!accessor.contains("t4 ="));
        for line in [
            "r.id = t0.x;",
            "r.inner[0].at = asfloat(uint2(t0.y, t0.z));",
            "r.inner[0].matrix = float2x2(asfloat(t0.w), asfloat(t1.y), asfloat(t1.x), asfloat(t1.z));",
            "r.inner[1].at = asfloat(uint2(t1.w, t2.x));",
            "r.size = int2(uint2(t3.y, t3.z));",
        ] {
            assert!(accessor.contains(line), "{line}\n{accessor}");
        }
    }

    #[test]
    fn nothing_unsupported_is_left() {
        let source = rewrite(include_str!("shaders.hlsl"));
        for construct in [
            "StructuredBuffer",
            "SV_InstanceID",
            "SV_ClipDistance",
            "atan2",
        ] {
            assert!(!source.contains(construct), "{construct}");
        }
        assert!(source.contains("Quad quad = quads_at(input.quad_id);"));
        assert_eq!(source.matches("clip(input.clip_distance);").count(), 6);
    }
}
