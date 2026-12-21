#include <metal_stdlib>
using namespace metal;

fragment float4 invert(
    float4 position [[position]],
    texture2d<float, access::read> source [[texture(0)]],
    constant float4& parameters [[buffer(0)]]
) {
    float4 color = source.read(uint2(position.xy));
    if (color.a <= 0.0) {
        return float4(0.0);
    }
    float3 straight = color.rgb / color.a;
    float3 flipped = straight + (1.0 - 2.0 * straight) * saturate(parameters.x);
    return float4(flipped * color.a, color.a);
}
